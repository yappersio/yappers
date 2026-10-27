//! The mailbox adapter reads and retires exact carrier work inside the source history writer.
#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::super::model::MessageArchiveHistoryEntry;
use super::*;

/// Reads only the carrier/source row appended by this already-prepared local change.
pub(crate) fn prepared_carrier_in_write(
    write: &redb::WriteTransaction,
    prepared: &PreparedDirectMessage,
) -> Result<Option<(DmSiblingCarrierIntent, MessageArchiveHistoryEntry)>, MessageArchiveStoreError>
{
    let subject = DmSiblingCarrierSubject(prepared.log_subject()?);
    let Some(intent) = load_in_write(write, subject)? else {
        return Ok(None);
    };
    let entry = prepared.carrier_entry_in_write(write, intent.history_seq)?;
    Ok(Some((intent, entry)))
}
/// Resolves one exact subject/revision against its current history log row.
pub(crate) fn load_in_write(
    write: &redb::WriteTransaction,
    subject: DmSiblingCarrierSubject,
) -> Result<Option<DmSiblingCarrierIntent>, MessageArchiveStoreError> {
    let encoded = subject.encode();
    let table = write.open_table(schema::DM_SIBLING_CARRIER)?;
    let Some(stored) = table
        .get(encoded.as_slice())?
        .and_then(|raw| decode_intent(raw.value()).ok())
    else {
        return Ok(None);
    };
    let current = write
        .open_table(schema::MESSAGE_ARCHIVE_LOG)?
        .get(log_subject_key(&encoded).as_slice())?
        .map(|raw| decode_sequence(raw.value()))
        .transpose()?;
    if current != Some(stored.history_seq) {
        return Ok(None);
    }
    let Some(meta) = load_meta(&table)? else {
        return Ok(None);
    };
    Ok(Some(DmSiblingCarrierIntent {
        subject,
        history_seq: stored.history_seq,
        revision: stored.revision,
        created_at_ms: stored.created_at_ms,
        delivery_id: delivery_id(&meta.key, &encoded),
    }))
}
/// Stages a read/clear packet against the actual watermark inside its source writer.
pub(crate) fn stage_marker_in_write(
    store: &crate::Store,
    write: &redb::WriteTransaction,
    author: &crate::mailbox_next::send_intent::OwnHistoryAuthor<'_>,
    account_id: AccountId,
    peer_account_id: AccountId,
    is_read: bool,
) -> Result<(), MessageArchiveStoreError> {
    let subject = DmSiblingCarrierSubject(if is_read {
        LogSubject::Read {
            account_id,
            peer_account_id,
        }
    } else {
        LogSubject::Clear {
            account_id,
            peer_account_id,
        }
    });
    let Some(intent) = load_in_write(write, subject)? else {
        return Ok(());
    };
    let definition = if is_read {
        schema::MESSAGE_ARCHIVE_READ_THROUGH_MS
    } else {
        schema::MESSAGE_ARCHIVE_CLEAR_THROUGH_MS
    };
    let key = super::super::keys::conversation_key(account_id, peer_account_id);
    let through = write
        .open_table(definition)?
        .get(key.as_slice())?
        .map(|raw| raw.value())
        .ok_or(MessageArchiveStoreError::PreparedStateChanged)?;
    if through
        > intent
            .created_at_ms
            .saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS)
    {
        return Ok(());
    }
    let entry = if is_read {
        MessageArchiveHistoryEntry::Read {
            history_seq: intent.history_seq,
            peer_account_id,
            through_created_at_ms: through,
        }
    } else {
        MessageArchiveHistoryEntry::Clear {
            history_seq: intent.history_seq,
            peer_account_id,
            through_created_at_ms: through,
        }
    };
    crate::mailbox_next::send_intent::stage_own_history_entry_in_write(
        store, write, author, &intent, &entry,
    )
    .map(|_| ())
    .map_err(|error| match error {
        crate::mailbox_next::MailboxError::Store(error) => MessageArchiveStoreError::Store(error),
        crate::mailbox_next::MailboxError::Archive(error) => error,
        _ => MessageArchiveStoreError::InvalidHistoryRequest,
    })
}
/// Removes only the exact carrier intent admitted to durable network preparation.
pub(crate) fn settle_in_write(
    write: &redb::WriteTransaction,
    intent: &DmSiblingCarrierIntent,
) -> Result<(), MessageArchiveStoreError> {
    let encoded = intent.subject.encode();
    let mut table = write.open_table(schema::DM_SIBLING_CARRIER)?;
    let stored = table
        .get(encoded.as_slice())?
        .map(|raw| decode_intent(raw.value()))
        .transpose()?;
    if !stored.is_some_and(|stored| {
        stored.revision == intent.revision && stored.history_seq == intent.history_seq
    }) {
        return Err(MessageArchiveStoreError::PreparedStateChanged);
    }
    table.remove(encoded.as_slice())?;
    let mut order = write.open_table(schema::DM_SIBLING_CARRIER_ORDER)?;
    remove_order_row_naming(&mut order, intent.history_seq, &encoded)
}
