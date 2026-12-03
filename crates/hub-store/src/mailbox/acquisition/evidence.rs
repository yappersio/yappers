//! Unsupported record envelopes have their own bounded scoped retention, never inbox-wide poison.
use super::*;
use hub_core::{
    bounded::BoundedBytes,
    mailbox::{
        frame_decode::PayloadStatus,
        ids::StoreId,
        ops::MailboxFrame,
        records::RecordKind,
        storage_types::{
            client_acquisition::ClientAcquisitionEvidence, client_control::ClientControlUsage,
        },
    },
};
use redb::ReadableDatabase;
/// bound: object -- the size of one item; nothing accumulates.
const MAX_EVIDENCE_BYTES: u64 = 64 * 1024 * 1024;
/// bound: live -- bounded by live state; rows of finished or removed items are deleted.
const MAX_EVIDENCE_ROWS: u32 = 1024;

/// Exact expected query scope; none of these selectors are accepted from response claims.
#[derive(Clone, Copy)]
pub struct AcquisitionQuery {
    /// Local account retaining encrypted evidence.
    pub account: AccountId,
    /// Account whose record was requested.
    pub peer: AccountId,
    /// Pinned source service.
    pub store: StoreId,
    /// Expected recovery or authority family.
    pub kind: RecordKind,
    /// Immutable record selector, or latest.
    pub record_id: Option<[u8; 32]>,
    /// Requested encrypted page ordinal.
    pub page_index: u32,
    /// Automatic or one explicit user's bounded retry identity.
    pub mode: AcquisitionMode,
}
fn retry(mode: AcquisitionMode) -> Option<[u8; 16]> {
    match mode {
        AcquisitionMode::Automatic => None,
        AcquisitionMode::ExplicitRetry(job) | AcquisitionMode::ExplicitRecovery(job) => Some(job),
    }
}
fn evidence_key(query: AcquisitionQuery, level: u32) -> Vec<u8> {
    let mut key = vec![1];
    key.extend_from_slice(query.account.as_bytes());
    key.extend_from_slice(query.peer.as_bytes());
    key.extend_from_slice(query.store.as_bytes());
    key.extend_from_slice(&query.kind.code().to_be_bytes());
    key.push(u8::from(query.record_id.is_some()));
    if let Some(record) = query.record_id {
        key.extend_from_slice(&record);
    }
    key.extend_from_slice(&query.page_index.to_be_bytes());
    key.extend_from_slice(&level.to_be_bytes());
    let retry = retry(query.mode);
    key.push(u8::from(retry.is_some()));
    if let Some(retry) = retry {
        key.extend_from_slice(&retry);
    }
    key
}
fn check(
    query: AcquisitionQuery,
    row: &ClientAcquisitionEvidence,
    level: u32,
) -> MailboxResult<()> {
    if row.account != query.account
        || row.peer != query.peer
        || row.store != query.store
        || row.kind != query.kind
        || row.record_id != query.record_id
        || row.page_index != query.page_index
        || row.format_level != level
        || row.retry != retry(query.mode)
    {
        return Err(MailboxError::Integrity("acquisition evidence scope"));
    }
    Ok(())
}
impl MailboxRepository<'_> {
    /// Suppresses the same query/format/retry only; other contacts, pages and stores proceed.
    pub fn acquisition_response_blocked(&self, query: AcquisitionQuery) -> MailboxResult<bool> {
        Ok(self
            .acquisition_evidence_at(query, hub_core::FORMAT_LEVEL)?
            .is_some())
    }
    /// Reads original opaque evidence for explicit inspection or a newer interpreter.
    pub fn acquisition_evidence_at(
        &self,
        query: AcquisitionQuery,
        level: u32,
    ) -> MailboxResult<Option<ClientAcquisitionEvidence>> {
        let database = self.store.database();
        let read = database.begin_read()?;
        let row = read
            .open_table(schema::MAILBOX_ACQUISITION_EVIDENCE)?
            .get(evidence_key(query, level).as_slice())?
            .map(|v| decode_canonical_body::<ClientAcquisitionEvidence>(v.value()))
            .transpose()?;
        if let Some(row) = &row {
            check(query, row, level)?;
        }
        Ok(row)
    }
    /// Preserves one exact unsupported envelope before marking its scoped query blocked.
    /// Identical retries retain the original time/bytes; changed opaque bytes never overwrite it.
    pub fn retain_acquisition_response(
        &self,
        query: AcquisitionQuery,
        frame: &[u8],
        now_ms: u64,
    ) -> MailboxResult<()> {
        if !matches!(
            query.kind,
            RecordKind::RECOVERY | RecordKind::ACCOUNT_AUTHORITY
        ) {
            return Err(MailboxError::InvalidInput("acquisition evidence kind"));
        }
        let decoded = MailboxFrame::decode_with_payload_status(frame)?;
        if !matches!(decoded.payload, PayloadStatus::Unknown { .. }) {
            return Err(MailboxError::InvalidInput(
                "acquisition evidence must be unsupported",
            ));
        }
        let level = hub_core::FORMAT_LEVEL;
        let key = evidence_key(query, level);
        let tx = crate::durable_write(&self.store.database())?;
        let mut table = tx.open_table(schema::MAILBOX_ACQUISITION_EVIDENCE)?;
        if let Some(old) = table.get(key.as_slice())? {
            let old: ClientAcquisitionEvidence = decode_canonical_body(old.value())?;
            check(query, &old, level)?;
            if old.frame.as_slice() != frame {
                return Err(MailboxError::ImmutableConflict);
            }
            return Ok(());
        }
        let row = ClientAcquisitionEvidence {
            account: query.account,
            peer: query.peer,
            store: query.store,
            kind: query.kind,
            record_id: query.record_id,
            page_index: query.page_index,
            frame: BoundedBytes::new(frame.to_vec())
                .map_err(|_| MailboxError::Capacity(MailboxPool::Control))?,
            format_level: level,
            observed_at_ms: now_ms,
            retry: retry(query.mode),
            ext: Default::default(),
        };
        let bytes = encode_canonical_body(&row)?;
        let mut usage = table
            .get(b"usage".as_slice())?
            .map(|v| decode_canonical_body::<ClientControlUsage>(v.value()))
            .transpose()?
            .unwrap_or(ClientControlUsage {
                rows: 0,
                bytes: 0,
                ext: Default::default(),
            });
        usage.rows = usage
            .rows
            .checked_add(1)
            .filter(|rows| *rows <= MAX_EVIDENCE_ROWS)
            .ok_or(MailboxError::Capacity(MailboxPool::Control))?;
        usage.bytes = usage
            .bytes
            .checked_add((key.len() + bytes.len()) as u64)
            .filter(|size| *size <= MAX_EVIDENCE_BYTES)
            .ok_or(MailboxError::Capacity(MailboxPool::Control))?;
        table.insert(key.as_slice(), bytes.as_slice())?;
        table.insert(
            b"usage".as_slice(),
            encode_canonical_body(&usage)?.as_slice(),
        )?;
        drop(table);
        tx.commit()?;
        Ok(())
    }
}
