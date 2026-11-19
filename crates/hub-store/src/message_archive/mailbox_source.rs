//! Current held-history lookup for atomic mailbox top-up selection; reuses the house log.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::{
    MessageArchiveHistoryEntry, MessageArchiveStoreError,
    history::{HistoryEntryTables, LogSubject},
    keys::{decode_sequence, log_row_key, log_subject_key},
};
use hub_core::ids::AccountId;

pub(crate) fn current_history_source(
    read: &redb::ReadTransaction,
    webxdc_key: Option<&hub_crypto::WebxdcStorageKey>,
    account: AccountId,
    history_seq: u64,
    now_ms: u64,
) -> Result<Option<MessageArchiveHistoryEntry>, MessageArchiveStoreError> {
    if history_seq == 0 {
        return Ok(None);
    }
    let log = read.open_table(crate::schema::MESSAGE_ARCHIVE_LOG)?;
    let Some(raw) = log.get(log_row_key(history_seq).as_slice())? else {
        return Ok(None);
    };
    let subject = LogSubject::decode(raw.value())?;
    if subject.account_id() != account {
        return Ok(None);
    }
    let current = log
        .get(log_subject_key(raw.value()).as_slice())?
        .map(|value| decode_sequence(value.value()))
        .transpose()?;
    if current != Some(history_seq) {
        return Ok(None);
    }
    Ok(HistoryEntryTables::open(read, webxdc_key)?
        .entry(history_seq, subject, now_ms)?
        .map(|(entry, _)| entry))
}
