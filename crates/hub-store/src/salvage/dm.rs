//! DM history from the old archive into the new one through the shared copied-history path.
//!
//! Each row is opened with the old device key, rebuilt as an ordinary DM history entry and
//! admitted exactly as a sibling's copy is: the destination seals it with its own device key,
//! refuses a conflicting delivery, and never takes a raw table row. Local clears and tombstones
//! are honoured, so cleared history does not come back.

use std::{ops::Bound, path::Path};

use hub_core::{
    bounded::BoundedBytes,
    direct_message::{
        DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE, DIRECT_MESSAGE_CONTENT_TYPE, DirectMessageText,
    },
    dm_history::{
        DecodedDmHistoryEntry, DmHistoryDelete, DmHistoryEdit, DmHistoryEditExt, DmHistoryMessage,
        DmHistoryReaction, DmHistoryRead,
    },
    dm_history_share::{DM_HISTORY_SHARE_ORIGIN_FRIEND_COPY, DmHistoryMessageExt},
    ids::AccountId,
    wire::{ActivityDirection, ContentType},
};
use hub_crypto::{
    DeviceKeyBundle, LocalMessageDirection, OsEntropy, open_local_message, open_local_message_body,
};
use redb::{ReadableDatabase, ReadableTable};

use crate::{
    Store,
    message_archive::{
        changes, codec, copied_history,
        keys::{self, decode_conversation_key},
        local_clear, reactions,
    },
    schema,
};

/// The most rows one category reads, matching the live archive's own unbounded history but
/// still bounding a garbage file.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
const MAX_ROWS: usize = 4_000_000;

/// Rows admitted before one durable commit. A crash loses at most this batch, which the next
/// run adds again; unchanged rows are found already present and skipped without a write.
const BATCH_ROWS: usize = 500;

/// What one DM import admitted, by kind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SalvageDmReport {
    pub account: Option<AccountId>,
    pub messages: u64,
    pub edits: u64,
    pub reactions: u64,
    pub deletes: u64,
    pub read_cursors: u64,
    pub damaged: u64,
    pub skipped: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum SalvageDmError {
    #[error(transparent)]
    Store(#[from] crate::StoreError),
    #[error(transparent)]
    Archive(#[from] crate::MessageArchiveStoreError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::LocalMessageError),
    #[error(transparent)]
    Entropy(#[from] hub_crypto::EntropyError),
    #[error(transparent)]
    Commit(#[from] redb::CommitError),
    #[error("the old archive does not open")]
    Unreadable,
    #[error("the old archive belongs to another account")]
    WrongAccount,
}

/// One page of the old archive's rows, with the key to resume after when more remain.
struct SalvagePage<T> {
    rows: Vec<(AccountId, T)>,
    next: Option<Vec<u8>>,
}

/// Reads up to `limit` rows after `after` from one old-archive table, decoding the rows it
/// understands. A row it cannot decode keeps its place in the key order and is dropped.
fn read_page<T>(
    database: &redb::Database,
    table: redb::TableDefinition<'static, &'static [u8], &'static [u8]>,
    after: Option<&[u8]>,
    limit: usize,
    decode: impl Fn(&[u8], &[u8]) -> Option<(AccountId, T)>,
) -> Result<SalvagePage<T>, SalvageDmError> {
    let read = database
        .begin_read()
        .map_err(|_| SalvageDmError::Unreadable)?;
    let Ok(table) = read.open_table(table) else {
        return Ok(SalvagePage {
            rows: Vec::new(),
            next: None,
        });
    };
    let lower = after.map_or(Bound::Unbounded, Bound::Excluded);
    let mut rows = Vec::new();
    let mut last: Option<Vec<u8>>;
    let mut visited = 0;
    for row in table
        .range::<&[u8]>((lower, Bound::Unbounded))
        .map_err(|_| SalvageDmError::Unreadable)?
    {
        let Ok((key, value)) = row else {
            continue;
        };
        visited += 1;
        last = Some(key.value().to_vec());
        if let Some(decoded) = decode(key.value(), value.value()) {
            rows.push(decoded);
        }
        if visited == limit {
            return Ok(SalvagePage { rows, next: last });
        }
    }
    Ok(SalvagePage { rows, next: None })
}

/// [`read_page`] for the old archive's read-cursor table, whose values are stored as `u64`.
fn read_u64_page<T>(
    database: &redb::Database,
    table: redb::TableDefinition<'static, &'static [u8], u64>,
    after: Option<&[u8]>,
    limit: usize,
    decode: impl Fn(&[u8], u64) -> Option<(AccountId, T)>,
) -> Result<SalvagePage<T>, SalvageDmError> {
    let read = database
        .begin_read()
        .map_err(|_| SalvageDmError::Unreadable)?;
    let Ok(table) = read.open_table(table) else {
        return Ok(SalvagePage {
            rows: Vec::new(),
            next: None,
        });
    };
    let lower = after.map_or(Bound::Unbounded, Bound::Excluded);
    let mut rows = Vec::new();
    let mut last: Option<Vec<u8>>;
    let mut visited = 0;
    for row in table
        .range::<&[u8]>((lower, Bound::Unbounded))
        .map_err(|_| SalvageDmError::Unreadable)?
    {
        let Ok((key, value)) = row else {
            continue;
        };
        visited += 1;
        last = Some(key.value().to_vec());
        if let Some(decoded) = decode(key.value(), value.value()) {
            rows.push(decoded);
        }
        if visited == limit {
            return Ok(SalvagePage { rows, next: last });
        }
    }
    Ok(SalvagePage { rows, next: None })
}

fn decode_message_row(key: &[u8], value: &[u8]) -> Option<(AccountId, crate::ArchivedMessage)> {
    let (account, archive_seq) = keys::decode_record_key(key).ok()?;
    let message = codec::decode_record(account, archive_seq, value).ok()?;
    Some((account, message))
}

fn decode_edit_row(key: &[u8], value: &[u8]) -> Option<(AccountId, crate::ArchivedEdit)> {
    let (account, target) = changes::decode_change_key(key).ok()?;
    let edit = changes::decode_edit(account, target, value).ok()?;
    Some((account, edit))
}

fn decode_reaction_row(key: &[u8], value: &[u8]) -> Option<(AccountId, crate::ArchivedReaction)> {
    let reaction = reactions::archived_reaction(key, value).ok()?;
    Some((reaction.account_id(), reaction))
}

type SalvageTombstone = (AccountId, hub_core::ids::DeliveryId, u64, AccountId);

fn decode_tombstone_row(key: &[u8], value: &[u8]) -> Option<(AccountId, SalvageTombstone)> {
    let (account, target) = changes::decode_change_key(key).ok()?;
    let tombstone = changes::decode_tombstone(value).ok()?;
    Some((
        account,
        (
            tombstone.peer_account_id,
            target,
            tombstone.deleted_at_ms,
            tombstone.author_account_id,
        ),
    ))
}

fn decode_read_cursor_row(
    key: &[u8],
    value: u64,
) -> Option<(AccountId, (AccountId, AccountId, u64))> {
    let (account, peer) = decode_conversation_key(key).ok()?;
    if value == 0 {
        return None;
    }
    Some((account, (account, peer, value)))
}

/// The account of a record or edit key, read without decoding the row's value.
fn record_row_account(key: &[u8], _value: &[u8]) -> Option<AccountId> {
    keys::decode_record_key(key)
        .ok()
        .map(|(account, _)| account)
}

fn change_row_account(key: &[u8], _value: &[u8]) -> Option<AccountId> {
    changes::decode_change_key(key)
        .ok()
        .map(|(account, _)| account)
}

fn reaction_row_account(key: &[u8], value: &[u8]) -> Option<AccountId> {
    reactions::archived_reaction(key, value)
        .ok()
        .map(|reaction| reaction.account_id())
}

fn read_cursor_row_account(key: &[u8], value: u64) -> Option<AccountId> {
    if value == 0 {
        return None;
    }
    decode_conversation_key(key)
        .ok()
        .map(|(account, _)| account)
}

/// Refuses a row of any account but `expected`, so a mixed archive never writes even its first
/// matching row.
fn check_account(
    seen: &mut Option<AccountId>,
    expected: AccountId,
    row: AccountId,
) -> Result<(), SalvageDmError> {
    if row != expected {
        return Err(SalvageDmError::WrongAccount);
    }
    seen.get_or_insert(row);
    Ok(())
}

/// Checks every row of one byte table against `expected`, page by page.
fn check_table(
    database: &redb::Database,
    table: redb::TableDefinition<'static, &'static [u8], &'static [u8]>,
    expected: AccountId,
    account: &mut Option<AccountId>,
    row_account: impl Fn(&[u8], &[u8]) -> Option<AccountId>,
) -> Result<(), SalvageDmError> {
    let mut after = None;
    let mut remaining = MAX_ROWS;
    while remaining > 0 {
        let take = remaining.min(BATCH_ROWS);
        let page = read_page(database, table, after.as_deref(), take, |key, value| {
            row_account(key, value).map(|account| (account, account))
        })?;
        remaining -= take;
        after = page.next;
        for (row_account, _) in page.rows {
            check_account(account, expected, row_account)?;
        }
        if after.is_none() {
            break;
        }
    }
    Ok(())
}

fn check_u64_table(
    database: &redb::Database,
    table: redb::TableDefinition<'static, &'static [u8], u64>,
    expected: AccountId,
    account: &mut Option<AccountId>,
    row_account: impl Fn(&[u8], u64) -> Option<AccountId>,
) -> Result<(), SalvageDmError> {
    let mut after = None;
    let mut remaining = MAX_ROWS;
    while remaining > 0 {
        let take = remaining.min(BATCH_ROWS);
        let page = read_u64_page(database, table, after.as_deref(), take, |key, value| {
            row_account(key, value).map(|account| (account, account))
        })?;
        remaining -= take;
        after = page.next;
        for (row_account, _) in page.rows {
            check_account(account, expected, row_account)?;
        }
        if after.is_none() {
            break;
        }
    }
    Ok(())
}

/// The old archive's account, checked over every row it decodes, so one foreign row refuses
/// the whole archive before anything is written. `None` when no table holds a decodable row.
fn archived_account(
    database: &redb::Database,
    expected: AccountId,
) -> Result<Option<AccountId>, SalvageDmError> {
    let mut account = None;
    check_table(
        database,
        schema::MESSAGE_ARCHIVE_RECORDS,
        expected,
        &mut account,
        record_row_account,
    )?;
    check_table(
        database,
        schema::MESSAGE_ARCHIVE_EDITS,
        expected,
        &mut account,
        change_row_account,
    )?;
    check_table(
        database,
        schema::MESSAGE_ARCHIVE_REACTIONS,
        expected,
        &mut account,
        reaction_row_account,
    )?;
    check_table(
        database,
        schema::MESSAGE_ARCHIVE_TOMBSTONES,
        expected,
        &mut account,
        change_row_account,
    )?;
    check_u64_table(
        database,
        schema::MESSAGE_ARCHIVE_READ_CURSORS,
        expected,
        &mut account,
        read_cursor_row_account,
    )?;
    Ok(account)
}

/// Local clears by conversation: the creation time and the old archive sequence each clear
/// already covers.
#[derive(Default)]
struct ClearWatermarks {
    through_ms: std::collections::BTreeMap<(AccountId, AccountId), u64>,
    through_seq: std::collections::BTreeMap<(AccountId, AccountId), u64>,
}

fn clear_watermarks(database_path: &Path) -> ClearWatermarks {
    let mut watermarks = ClearWatermarks::default();
    let Ok(database) = crate::database_handle::open_database_file(database_path, true) else {
        return watermarks;
    };
    let Ok(read) = database.begin_read() else {
        return watermarks;
    };
    if let Ok(table) = read.open_table(schema::MESSAGE_ARCHIVE_CLEAR_THROUGH_MS)
        && let Ok(rows) = table.iter()
    {
        for row in rows.flatten().take(MAX_ROWS) {
            let (key, value) = row;
            if let Ok(conversation) = decode_conversation_key(key.value()) {
                watermarks.through_ms.insert(conversation, value.value());
            }
        }
    }
    if let Ok(table) = read.open_table(schema::MESSAGE_ARCHIVE_LOCAL_CLEARS)
        && let Ok(rows) = table.iter()
    {
        for row in rows.flatten().take(MAX_ROWS) {
            let (key, _) = row;
            let Ok(conversation) = decode_conversation_key(key.value()) else {
                continue;
            };
            if let Ok(boundary) = local_clear::boundary(&table, conversation.0, conversation.1) {
                watermarks
                    .through_seq
                    .insert(conversation, boundary.through_seq);
            }
        }
    }
    watermarks
}

/// Imports the old DM history into `store`, sealing each admitted row with `new_device`.
#[expect(
    clippy::too_many_arguments,
    reason = "one import names its destination, source, account, two devices, clock and cancel hook"
)]
pub fn import_dm_history(
    store: &Store,
    database_path: &Path,
    expected_account: AccountId,
    old_device: &DeviceKeyBundle,
    new_device: &DeviceKeyBundle,
    now_ms: u64,
    cancelled: impl Fn() -> bool,
    mut progress: impl FnMut(&SalvageDmReport),
) -> Result<SalvageDmReport, SalvageDmError> {
    let database = crate::database_handle::open_database_file(database_path, true)
        .map_err(|_| SalvageDmError::Unreadable)?;
    // An archive with no decodable row has nothing to import, not a failure.
    let Some(account) = archived_account(&database, expected_account)? else {
        return Ok(SalvageDmReport::default());
    };
    let clears = clear_watermarks(database_path);
    let mut report = SalvageDmReport {
        account: Some(account),
        damaged: 0,
        ..Default::default()
    };
    let mut tombstoned = std::collections::BTreeSet::new();
    let mut after = None;
    let mut remaining = MAX_ROWS;
    while remaining > 0 {
        let take = remaining.min(BATCH_ROWS);
        let page = read_page(
            &database,
            schema::MESSAGE_ARCHIVE_TOMBSTONES,
            after.as_deref(),
            take,
            decode_tombstone_row,
        )?;
        remaining -= take;
        after = page.next;
        tombstoned.extend(page.rows.into_iter().map(|(_, (_, target, _, _))| target));
        if after.is_none() {
            break;
        }
    }
    let mut entropy = OsEntropy;

    let mut batch: Vec<(AccountId, AccountId, DecodedDmHistoryEntry)> =
        Vec::with_capacity(BATCH_ROWS);
    let mut after = None;
    let mut remaining = MAX_ROWS;
    while remaining > 0 {
        let take = remaining.min(BATCH_ROWS);
        let page = read_page(
            &database,
            schema::MESSAGE_ARCHIVE_RECORDS,
            after.as_deref(),
            take,
            decode_message_row,
        )?;
        remaining -= take;
        after = page.next;
        for (_row_account, message) in page.rows {
            if cancelled() {
                return Ok(report);
            }
            let conversation = (account, message.peer_account_id());
            let cleared = clears
                .through_ms
                .get(&conversation)
                .is_some_and(|through| message.created_at_ms() <= *through)
                || clears
                    .through_seq
                    .get(&conversation)
                    .is_some_and(|through| message.archive_seq() <= *through);
            if cleared || tombstoned.contains(&message.delivery_id()) {
                report.skipped += 1;
                continue;
            }
            match message_entry(old_device, &message) {
                Ok(entry) => {
                    // A re-run finds its own admitted rows and never opens a writer for one.
                    if store
                        .message_archive()
                        .has_message(account, message.delivery_id())
                    {
                        report.skipped += 1;
                        continue;
                    }
                    batch.push((account, message.peer_account_id(), entry));
                    if batch.len() >= BATCH_ROWS {
                        flush_batch(
                            store,
                            new_device,
                            old_device,
                            &mut batch,
                            RowKind::Message,
                            now_ms,
                            &mut entropy,
                            &mut report,
                        )?;
                    }
                }
                Err(_) => report.damaged += 1,
            }
            progress(&report);
        }
        if after.is_none() {
            break;
        }
    }
    flush_batch(
        store,
        new_device,
        old_device,
        &mut batch,
        RowKind::Message,
        now_ms,
        &mut entropy,
        &mut report,
    )?;

    let mut edit_targets = std::collections::BTreeSet::new();
    let mut after = None;
    let mut remaining = MAX_ROWS;
    while remaining > 0 {
        let take = remaining.min(BATCH_ROWS);
        let page = read_page(
            &database,
            schema::MESSAGE_ARCHIVE_EDITS,
            after.as_deref(),
            take,
            decode_edit_row,
        )?;
        remaining -= take;
        after = page.next;
        for (_row_account, edit) in page.rows {
            if cancelled() {
                return Ok(report);
            }
            let entry = match edit_entry(old_device, &edit) {
                Ok(entry) => entry,
                Err(_) => {
                    report.damaged += 1;
                    continue;
                }
            };
            // A second change to the same DM prepares against the overlay the first one wrote, so
            // the first batch commits before it.
            if !edit_targets.insert(edit.target()) {
                flush_batch(
                    store,
                    new_device,
                    old_device,
                    &mut batch,
                    RowKind::Edit,
                    now_ms,
                    &mut entropy,
                    &mut report,
                )?;
                edit_targets.clear();
                edit_targets.insert(edit.target());
            }
            batch.push((account, edit.peer_account_id(), entry));
            if batch.len() >= BATCH_ROWS {
                flush_batch(
                    store,
                    new_device,
                    old_device,
                    &mut batch,
                    RowKind::Edit,
                    now_ms,
                    &mut entropy,
                    &mut report,
                )?;
                edit_targets.clear();
            }
            progress(&report);
        }
        if after.is_none() {
            break;
        }
    }
    flush_batch(
        store,
        new_device,
        old_device,
        &mut batch,
        RowKind::Edit,
        now_ms,
        &mut entropy,
        &mut report,
    )?;

    let mut reaction_targets = std::collections::BTreeSet::new();
    let mut after = None;
    let mut remaining = MAX_ROWS;
    while remaining > 0 {
        let take = remaining.min(BATCH_ROWS);
        let page = read_page(
            &database,
            schema::MESSAGE_ARCHIVE_REACTIONS,
            after.as_deref(),
            take,
            decode_reaction_row,
        )?;
        remaining -= take;
        after = page.next;
        for (_row_account, reaction) in page.rows {
            if cancelled() {
                return Ok(report);
            }
            let entry = match reaction_entry(old_device, &reaction) {
                Ok(entry) => entry,
                Err(_) => {
                    report.damaged += 1;
                    continue;
                }
            };
            if !reaction_targets.insert(reaction.target()) {
                flush_batch(
                    store,
                    new_device,
                    old_device,
                    &mut batch,
                    RowKind::Reaction,
                    now_ms,
                    &mut entropy,
                    &mut report,
                )?;
                reaction_targets.clear();
                reaction_targets.insert(reaction.target());
            }
            batch.push((account, reaction.peer_account_id(), entry));
            if batch.len() >= BATCH_ROWS {
                flush_batch(
                    store,
                    new_device,
                    old_device,
                    &mut batch,
                    RowKind::Reaction,
                    now_ms,
                    &mut entropy,
                    &mut report,
                )?;
                reaction_targets.clear();
            }
            progress(&report);
        }
        if after.is_none() {
            break;
        }
    }
    flush_batch(
        store,
        new_device,
        old_device,
        &mut batch,
        RowKind::Reaction,
        now_ms,
        &mut entropy,
        &mut report,
    )?;

    let mut delete_targets = std::collections::BTreeSet::new();
    let mut after = None;
    let mut remaining = MAX_ROWS;
    while remaining > 0 {
        let take = remaining.min(BATCH_ROWS);
        let page = read_page(
            &database,
            schema::MESSAGE_ARCHIVE_TOMBSTONES,
            after.as_deref(),
            take,
            decode_tombstone_row,
        )?;
        remaining -= take;
        after = page.next;
        for (_, (peer, target, deleted_at_ms, author)) in page.rows {
            if cancelled() {
                return Ok(report);
            }
            let entry = DecodedDmHistoryEntry::Delete(DmHistoryDelete {
                target,
                direction: if author == peer {
                    hub_core::wire::ActivityDirection::RECEIVED
                } else {
                    hub_core::wire::ActivityDirection::SENT
                },
                deleted_at_ms,
                ext: Default::default(),
            });
            if !delete_targets.insert(target) {
                flush_batch(
                    store,
                    new_device,
                    old_device,
                    &mut batch,
                    RowKind::Delete,
                    now_ms,
                    &mut entropy,
                    &mut report,
                )?;
                delete_targets.clear();
                delete_targets.insert(target);
            }
            batch.push((account, peer, entry));
            if batch.len() >= BATCH_ROWS {
                flush_batch(
                    store,
                    new_device,
                    old_device,
                    &mut batch,
                    RowKind::Delete,
                    now_ms,
                    &mut entropy,
                    &mut report,
                )?;
                delete_targets.clear();
            }
            progress(&report);
        }
        if after.is_none() {
            break;
        }
    }
    flush_batch(
        store,
        new_device,
        old_device,
        &mut batch,
        RowKind::Delete,
        now_ms,
        &mut entropy,
        &mut report,
    )?;

    let mut read_targets = std::collections::BTreeSet::new();
    let mut after = None;
    let mut remaining = MAX_ROWS;
    while remaining > 0 {
        let take = remaining.min(BATCH_ROWS);
        let page = read_u64_page(
            &database,
            schema::MESSAGE_ARCHIVE_READ_CURSORS,
            after.as_deref(),
            take,
            decode_read_cursor_row,
        )?;
        remaining -= take;
        after = page.next;
        for (_row_account, (_, peer, through_created_at_ms)) in page.rows {
            if cancelled() {
                return Ok(report);
            }
            let entry = DecodedDmHistoryEntry::Read(DmHistoryRead {
                through_created_at_ms,
                ext: Default::default(),
            });
            if !read_targets.insert(peer) {
                flush_batch(
                    store,
                    new_device,
                    old_device,
                    &mut batch,
                    RowKind::Read,
                    now_ms,
                    &mut entropy,
                    &mut report,
                )?;
                read_targets.clear();
                read_targets.insert(peer);
            }
            batch.push((account, peer, entry));
            if batch.len() >= BATCH_ROWS {
                flush_batch(
                    store,
                    new_device,
                    old_device,
                    &mut batch,
                    RowKind::Read,
                    now_ms,
                    &mut entropy,
                    &mut report,
                )?;
                read_targets.clear();
            }
            progress(&report);
        }
        if after.is_none() {
            break;
        }
    }
    flush_batch(
        store,
        new_device,
        old_device,
        &mut batch,
        RowKind::Read,
        now_ms,
        &mut entropy,
        &mut report,
    )?;
    Ok(report)
}

/// Which counter a batch row's outcome feeds.
#[derive(Clone, Copy)]
enum RowKind {
    Message,
    Edit,
    Reaction,
    Delete,
    Read,
}

fn count_row(report: &mut SalvageDmReport, kind: RowKind, outcome: Result<bool, SalvageDmError>) {
    match outcome {
        Ok(true) => match kind {
            RowKind::Message => report.messages += 1,
            RowKind::Edit => report.edits += 1,
            RowKind::Reaction => report.reactions += 1,
            RowKind::Delete => report.deletes += 1,
            RowKind::Read => report.read_cursors += 1,
        },
        Ok(false) => report.skipped += 1,
        Err(_) => match kind {
            RowKind::Delete | RowKind::Read => report.skipped += 1,
            _ => report.damaged += 1,
        },
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "one batch binds its destination, source, device, clock and entropy"
)]
fn flush_batch(
    store: &Store,
    new_device: &DeviceKeyBundle,
    old_device: &DeviceKeyBundle,
    batch: &mut Vec<(AccountId, AccountId, DecodedDmHistoryEntry)>,
    kind: RowKind,
    now_ms: u64,
    entropy: &mut impl hub_crypto::EntropySource,
    report: &mut SalvageDmReport,
) -> Result<(), SalvageDmError> {
    if batch.is_empty() {
        return Ok(());
    }
    let outcomes = admit_batch(store, new_device, old_device, batch, now_ms, entropy)?;
    for outcome in outcomes {
        count_row(report, kind, outcome);
    }
    batch.clear();
    Ok(())
}

fn admit_batch(
    store: &Store,
    new_device: &DeviceKeyBundle,
    old_device: &DeviceKeyBundle,
    rows: &[(AccountId, AccountId, DecodedDmHistoryEntry)],
    now_ms: u64,
    entropy: &mut impl hub_crypto::EntropySource,
) -> Result<Vec<Result<bool, SalvageDmError>>, SalvageDmError> {
    let write = crate::durable_write(&store.database())?;
    let mut outcomes = Vec::with_capacity(rows.len());
    for (account, peer, entry) in rows {
        let source = copied_history::CopiedHistorySource {
            account: *account,
            peer: *peer,
            sibling: old_device.device_id(),
            generation: old_device.generation(),
            admitted_at_ms: now_ms,
        };
        let outcome = match copied_history::prepare_copied_history_in_write(
            store, &write, new_device, source, entry, entropy,
        ) {
            Ok(prepared) => copied_history::apply_copied_history_in_write(store, &write, &prepared)
                .map(|commit| commit.changed)
                .map_err(SalvageDmError::from),
            Err(error) => Err(SalvageDmError::from(error)),
        };
        outcomes.push(outcome);
    }
    write.commit()?;
    Ok(outcomes)
}

fn message_entry(
    old_device: &DeviceKeyBundle,
    message: &crate::ArchivedMessage,
) -> Result<DecodedDmHistoryEntry, SalvageDmError> {
    let binding = message.binding(old_device)?;
    let body = open_local_message_body(old_device, &binding, message.sealed())?;
    let content_type = match message.body() {
        crate::ArchivedMessageBody::Text => DIRECT_MESSAGE_CONTENT_TYPE,
        crate::ArchivedMessageBody::Attachments => DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE,
        crate::ArchivedMessageBody::Gif => {
            hub_core::direct_message::DIRECT_MESSAGE_GIF_CONTENT_TYPE
        }
    };
    Ok(DecodedDmHistoryEntry::Message(DmHistoryMessage {
        direction: match message.direction() {
            LocalMessageDirection::Incoming => ActivityDirection::RECEIVED,
            LocalMessageDirection::Outgoing => ActivityDirection::SENT,
        },
        delivery_id: message.delivery_id(),
        packet_id: message.packet_id(),
        created_at_ms: message.created_at_ms(),
        content_type: ContentType::new(content_type.to_owned())
            .map_err(|_| SalvageDmError::Unreadable)?,
        body: BoundedBytes::new(body).map_err(|_| SalvageDmError::Unreadable)?,
        ext: DmHistoryMessageExt {
            origin: message
                .is_friend_copy()
                .then_some(DM_HISTORY_SHARE_ORIGIN_FRIEND_COPY),
            ..Default::default()
        },
    }))
}

fn edit_entry(
    old_device: &DeviceKeyBundle,
    edit: &crate::ArchivedEdit,
) -> Result<DecodedDmHistoryEntry, SalvageDmError> {
    let binding = edit.binding(old_device)?;
    let text = open_local_message(old_device, &binding, edit.sealed())?;
    Ok(DecodedDmHistoryEntry::Edit(DmHistoryEdit {
        target: edit.target(),
        edit_delivery_id: edit.edit_delivery_id(),
        edit_packet_id: edit.edit_packet_id(),
        edited_at_ms: edit.edited_at_ms(),
        text: DirectMessageText::new(text).map_err(|_| SalvageDmError::Unreadable)?,
        ext: DmHistoryEditExt {
            direction: Some(match edit.direction() {
                LocalMessageDirection::Incoming => ActivityDirection::RECEIVED,
                LocalMessageDirection::Outgoing => ActivityDirection::SENT,
            }),
            revision: (edit.revision() > 0).then_some(edit.revision()),
            unknown: Default::default(),
        },
    }))
}

fn reaction_entry(
    old_device: &DeviceKeyBundle,
    reaction: &crate::ArchivedReaction,
) -> Result<DecodedDmHistoryEntry, SalvageDmError> {
    let opened = reaction.open(old_device)?;
    Ok(DecodedDmHistoryEntry::Reaction(DmHistoryReaction {
        target: reaction.target(),
        reaction_delivery_id: reaction.delivery_id(),
        reactor: reaction.reactor(),
        emojis: opened.emojis,
        revision: opened.revision,
        reacted_at_ms: reaction.reacted_at_ms(),
        ext: Default::default(),
    }))
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn copied_history_is_re_sealed_by_the_new_device_and_a_second_run_adds_nothing() {
        let source_directory = tempdir().unwrap();
        let source = Store::open(Some(source_directory.path())).unwrap();
        let (old_device, account, peer) =
            crate::message_archive::tests::salvage_fixture(&source, 31);
        drop(source);

        let destination_directory = tempdir().unwrap();
        let destination = Store::open(Some(destination_directory.path())).unwrap();
        let new_device = crate::message_archive::tests::salvage_device(32);
        let report = import_dm_history(
            &destination,
            &source_directory.path().join("hub.redb"),
            account,
            &old_device,
            &new_device,
            2_000,
            || false,
            |_| {},
        )
        .unwrap();
        assert_eq!(report.messages, 2);
        let page = destination
            .message_archive()
            .page(account, peer, None, 10)
            .unwrap();
        assert_eq!(page.messages.len(), 2);
        assert!(page.messages.iter().all(|message| {
            message.binding(&new_device).is_ok() && message.binding(&old_device).is_err()
        }));

        let again = import_dm_history(
            &destination,
            &source_directory.path().join("hub.redb"),
            account,
            &old_device,
            &new_device,
            2_001,
            || false,
            |_| {},
        )
        .unwrap();
        assert_eq!(again.messages, 0);
        assert_eq!(again.damaged, 0);
        assert_eq!(
            destination
                .message_archive()
                .page(account, peer, None, 10)
                .unwrap()
                .messages
                .len(),
            2
        );
    }

    /// M2: a friend's shared copy stays a friend copy after the import, so the peer's real
    /// delivery can still replace it, and its unverified text is never trusted as delivered.
    #[test]
    fn a_salvaged_friend_copy_keeps_its_friend_copy_origin() {
        let source_directory = tempdir().unwrap();
        let source = Store::open(Some(source_directory.path())).unwrap();
        let (old_device, account, peer, delivery_id) =
            crate::message_archive::tests::salvage_friend_copy_fixture(&source, 33);
        drop(source);

        let destination_directory = tempdir().unwrap();
        let destination = Store::open(Some(destination_directory.path())).unwrap();
        let new_device = crate::message_archive::tests::salvage_device(34);
        let report = import_dm_history(
            &destination,
            &source_directory.path().join("hub.redb"),
            account,
            &old_device,
            &new_device,
            3_000,
            || false,
            |_| {},
        )
        .unwrap();
        assert_eq!(report.messages, 1);
        let message = destination
            .message_archive()
            .message(account, delivery_id)
            .unwrap()
            .unwrap();
        assert_eq!(message.peer_account_id(), peer);
        assert_eq!(message.origin(), crate::ArchivedMessageOrigin::FriendCopy);
    }

    /// M3: the old archive is read in pages, so an archive larger than one page never sits in
    /// memory at once.
    #[test]
    fn the_old_archive_streams_in_pages_no_larger_than_one_batch() {
        let source_directory = tempdir().unwrap();
        let source = Store::open(Some(source_directory.path())).unwrap();
        crate::message_archive::tests::salvage_messages_fixture(&source, 71, 1_201);
        drop(source);

        let database = crate::database_handle::open_database_file(
            source_directory.path().join("hub.redb"),
            true,
        )
        .expect("the old archive opens");
        let mut after = None;
        let mut pages = 0;
        let mut seen = 0;
        loop {
            let page = read_page(
                &database,
                schema::MESSAGE_ARCHIVE_RECORDS,
                after.as_deref(),
                BATCH_ROWS,
                decode_message_row,
            )
            .unwrap();
            assert!(!page.rows.is_empty() && page.rows.len() <= BATCH_ROWS);
            pages += 1;
            seen += page.rows.len();
            after = page.next;
            if after.is_none() {
                break;
            }
        }
        assert!(pages >= 3, "the archive streams over several pages");
        assert_eq!(seen, 1_201);
    }

    /// M3: a retry after a failed, cancelled or killed import has no work folder left. The
    /// import source is still a repaired copy, so the old archive opens and its DMs arrive
    /// instead of the `Unreadable` failure a raw copy of an unclean file gives.
    #[test]
    fn a_retry_after_a_failed_import_reads_a_repaired_database_copy() {
        use crate::salvage::reader::SalvageReader;

        let directory = tempdir().unwrap();
        let source_directory = directory.path().join("old");
        let source = Store::open(Some(&source_directory)).unwrap();
        let (old_device, account, peer) =
            crate::message_archive::tests::salvage_fixture(&source, 31);
        drop(source);
        // A killed writer leaves redb's recovery-required bit set in the header's god byte
        // (after the magic number). The scan's snapshot open repairs it in memory only; the
        // import reads a repaired copy.
        let database = source_directory.join("hub.redb");
        crate::database_handle::patch_database_bytes_for_test(&database, 0, |bytes| {
            assert_eq!(&bytes[..9], b"redb\x1a\x0a\xa9\x0d\x0a");
            bytes[9] |= 0x02;
        });
        let unclean = std::fs::read(&database).unwrap();

        let work = directory.path().join("work");
        let scan = SalvageReader::new(&source_directory, &work)
            .scan()
            .expect("scan");
        assert!(scan.report.database.read_only, "the snapshot open reads it");
        assert_eq!(
            std::fs::read(&database).unwrap(),
            unclean,
            "a snapshot open never changes the old file"
        );

        let copy = SalvageReader::new(&source_directory, &work)
            .database_copy()
            .expect("the retry copy is repaired");
        let destination_directory = tempdir().unwrap();
        let destination = Store::open(Some(destination_directory.path())).unwrap();
        let new_device = crate::message_archive::tests::salvage_device(32);
        let report = import_dm_history(
            &destination,
            &copy,
            account,
            &old_device,
            &new_device,
            2_000,
            || false,
            |_| {},
        )
        .expect("a retry after a failed import imports the old DMs");
        assert_eq!(report.messages, 2);
        assert_eq!(
            destination
                .message_archive()
                .page(account, peer, None, 10)
                .unwrap()
                .messages
                .len(),
            2
        );
    }

    #[test]
    fn rows_of_another_account_are_refused_before_anything_is_written() {
        let source_directory = tempdir().unwrap();
        let source = Store::open(Some(source_directory.path())).unwrap();
        let (old_device, account, peer) =
            crate::message_archive::tests::salvage_fixture(&source, 41);
        drop(source);

        let destination_directory = tempdir().unwrap();
        let destination = Store::open(Some(destination_directory.path())).unwrap();
        let new_device = crate::message_archive::tests::salvage_device(42);
        let other = AccountId::from_bytes([0x99; 32]);
        let error = import_dm_history(
            &destination,
            &source_directory.path().join("hub.redb"),
            other,
            &old_device,
            &new_device,
            2_000,
            || false,
            |_| {},
        )
        .unwrap_err();
        assert!(matches!(error, SalvageDmError::WrongAccount));
        assert!(
            destination
                .message_archive()
                .page(account, peer, None, 10)
                .unwrap()
                .messages
                .is_empty()
        );
    }

    #[test]
    fn an_empty_archive_is_nothing_to_import() {
        let source_directory = tempdir().unwrap();
        let source = Store::open(Some(source_directory.path())).unwrap();
        drop(source);

        let destination_directory = tempdir().unwrap();
        let destination = Store::open(Some(destination_directory.path())).unwrap();
        let report = import_dm_history(
            &destination,
            &source_directory.path().join("hub.redb"),
            AccountId::from_bytes([0x11; 32]),
            &crate::message_archive::tests::salvage_device(61),
            &crate::message_archive::tests::salvage_device(62),
            2_000,
            || false,
            |_| {},
        )
        .unwrap();

        assert_eq!(report, SalvageDmReport::default());
    }

    #[test]
    fn one_row_of_another_account_refuses_the_whole_archive() {
        let source_directory = tempdir().unwrap();
        let source = Store::open(Some(source_directory.path())).unwrap();
        let (old_device, account, peer) =
            crate::message_archive::tests::salvage_fixture(&source, 61);
        let _ = crate::message_archive::tests::salvage_fixture(&source, 71);
        drop(source);

        let destination_directory = tempdir().unwrap();
        let destination = Store::open(Some(destination_directory.path())).unwrap();
        let error = import_dm_history(
            &destination,
            &source_directory.path().join("hub.redb"),
            account,
            &old_device,
            &crate::message_archive::tests::salvage_device(62),
            2_000,
            || false,
            |_| {},
        )
        .unwrap_err();

        assert!(matches!(error, SalvageDmError::WrongAccount));
        assert!(
            destination
                .message_archive()
                .page(account, peer, None, 10)
                .unwrap()
                .messages
                .is_empty()
        );
    }

    #[test]
    fn a_cancelled_import_stops_between_batches_and_the_next_run_finishes() {
        let source_directory = tempdir().unwrap();
        let source = Store::open(Some(source_directory.path())).unwrap();
        let (old_device, account, peer) =
            crate::message_archive::tests::salvage_messages_fixture(&source, 51, 5_000);
        drop(source);

        let destination_directory = tempdir().unwrap();
        let destination = Store::open(Some(destination_directory.path())).unwrap();
        let new_device = crate::message_archive::tests::salvage_device(52);
        let checks = std::cell::Cell::new(0_u32);
        let report = import_dm_history(
            &destination,
            &source_directory.path().join("hub.redb"),
            account,
            &old_device,
            &new_device,
            2_000,
            || {
                checks.set(checks.get() + 1);
                checks.get() > 510
            },
            |_| {},
        )
        .unwrap();
        assert_eq!(report.messages, 500);
        assert_eq!(
            destination
                .message_archive()
                .usage(account, peer)
                .unwrap()
                .conversation_messages,
            500
        );

        let report = import_dm_history(
            &destination,
            &source_directory.path().join("hub.redb"),
            account,
            &old_device,
            &new_device,
            2_001,
            || false,
            |_| {},
        )
        .unwrap();
        assert_eq!(report.messages, 4_500);
        assert_eq!(
            destination
                .message_archive()
                .usage(account, peer)
                .unwrap()
                .conversation_messages,
            5_000
        );
    }

    #[test]
    fn five_thousand_rows_commit_once_per_batch_and_a_second_run_writes_nothing() {
        let source_directory = tempdir().unwrap();
        let source = Store::open(Some(source_directory.path())).unwrap();
        let (old_device, account, peer) =
            crate::message_archive::tests::salvage_messages_fixture(&source, 51, 5_000);
        drop(source);

        let destination_directory = tempdir().unwrap();
        let destination = Store::open(Some(destination_directory.path())).unwrap();
        let new_device = crate::message_archive::tests::salvage_device(52);
        let _ = crate::db::take_durable_writes_for_test();
        let report = import_dm_history(
            &destination,
            &source_directory.path().join("hub.redb"),
            account,
            &old_device,
            &new_device,
            2_000,
            || false,
            |_| {},
        )
        .unwrap();
        assert_eq!(report.messages, 5_000);
        // 5,000 rows at 500 a batch: ten durable commits, not one per row.
        assert_eq!(crate::db::take_durable_writes_for_test(), 10);
        assert_eq!(
            destination
                .message_archive()
                .usage(account, peer)
                .unwrap()
                .conversation_messages,
            5_000
        );

        let _ = crate::db::take_durable_writes_for_test();
        let again = import_dm_history(
            &destination,
            &source_directory.path().join("hub.redb"),
            account,
            &old_device,
            &new_device,
            2_001,
            || false,
            |_| {},
        )
        .unwrap();
        assert_eq!(again.messages, 0);
        assert_eq!(again.skipped, 5_000);
        assert_eq!(crate::db::take_durable_writes_for_test(), 0);
    }
}
