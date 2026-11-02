//! Scan hints never consume custody; future responses use an independent bounded pool.

use super::{MailboxError, MailboxRepository, MailboxResult, schema};
use hub_core::{
    bounded::BoundedBytes,
    codec::{
        CanonicalBody, decode_canonical_body, decode_canonical_body_preserving_unknown,
        encode_canonical_body,
    },
    ids::AccountId,
    mailbox::{
        ids::{CopyId, StoreId},
        ops::{FrameKind, MailboxFrame},
        storage_types::client_fetch::{ClientFetchEvidence, ClientFetchHint},
    },
};
use redb::{ReadableDatabase, ReadableTable};

impl MailboxRepository<'_> {
    /// Reads an optional non-authorizing hint; a restarted coordinator still sweeps
    /// from zero. Unknown rows are retained and returned as a feature-local error.
    pub fn fetch_hint(
        &self,
        account: AccountId,
        store: StoreId,
    ) -> MailboxResult<Option<ClientFetchHint>> {
        let db = self.store.database();
        let read = db.begin_read()?;
        let table = read.open_table(schema::MAILBOX_FETCH_HINTS)?;
        table
            .get(key(account, store).as_slice())?
            .map(|row| {
                let value: ClientFetchHint = decode_canonical_body(row.value())?;
                if value.account != account || value.store != store {
                    return Err(MailboxError::Integrity("fetch hint ownership"));
                }
                Ok(value)
            })
            .transpose()
    }

    /// Persists the next hint without changing any receive identity or ACK row.
    pub fn checkpoint_fetch(
        &self,
        account: AccountId,
        store: StoreId,
        after_seq: u64,
        more: bool,
    ) -> MailboxResult<()> {
        let write = crate::durable_write(&self.store.database())?;
        {
            let mut table = write.open_table(schema::MAILBOX_FETCH_HINTS)?;
            let key = key(account, store);
            let mut row = match table.get(key.as_slice())? {
                Some(bytes) => decode_canonical_body::<ClientFetchHint>(bytes.value())?,
                None => ClientFetchHint {
                    account,
                    store,
                    after_seq: 0,
                    more: false,
                    format_level: hub_core::FORMAT_LEVEL,
                    ext: Default::default(),
                },
            };
            if row.account != account || row.store != store {
                return Err(MailboxError::Integrity("fetch hint ownership"));
            }
            row.after_seq = if more { after_seq } else { 0 };
            row.more = more;
            row.format_level = hub_core::FORMAT_LEVEL;
            table.insert(key.as_slice(), encode_canonical_body(&row)?.as_slice())?;
        }
        write.commit()?;
        Ok(())
    }

    /// Retains one exact unsupported current response under the separate 64-MiB/
    /// 1,024-item evidence cap. Identical observations neither grow nor renew it.
    /// No received/held identity, receipt or ACK is created by this method.
    pub fn retain_fetch_evidence(
        &self,
        account: AccountId,
        store: StoreId,
        copy_id: Option<CopyId>,
        frame: &[u8],
        observed_at_ms: u64,
    ) -> MailboxResult<()> {
        let (envelope, _) = decode_canonical_body_preserving_unknown::<MailboxFrame>(frame)?;
        if !matches!(
            envelope.kind,
            FrameKind::PENDING_REPLY | FrameKind::GET_REPLY | FrameKind::ERROR
        ) || frame.len() > MailboxFrame::MAX_BODY_BYTES
        {
            return Err(MailboxError::InvalidInput(
                "fetch evidence is not a response",
            ));
        }
        let key = evidence_key(account, store, copy_id);
        let row = ClientFetchEvidence {
            account,
            store,
            copy_id,
            frame: BoundedBytes::new(frame.to_vec())
                .map_err(|_| MailboxError::InvalidInput("fetch evidence length"))?,
            format_level: hub_core::FORMAT_LEVEL,
            observed_at_ms,
            ext: Default::default(),
        };
        let bytes = encode_canonical_body(&row)?;
        let write = crate::durable_write(&self.store.database())?;
        {
            let mut table = write.open_table(schema::MAILBOX_FETCH_EVIDENCE)?;
            let previous = table
                .get(key.as_slice())?
                .map(|value| value.value().to_vec());
            let bytes = if let Some(previous) = previous.as_deref() {
                let mut original: ClientFetchEvidence = decode_canonical_body(previous)?;
                if original.account != account
                    || original.store != store
                    || original.copy_id != copy_id
                {
                    return Err(MailboxError::Integrity("fetch evidence ownership"));
                }
                if original.format_level >= hub_core::FORMAT_LEVEL {
                    return Ok(());
                }
                // Keep the first exact evidence. A new request ID or changed
                // Pending page cannot create an unbounded same-format archive.
                original.format_level = hub_core::FORMAT_LEVEL;
                encode_canonical_body(&original)?
            } else {
                bytes
            };
            super::quarantine::charge_fetch(
                &write,
                account,
                store,
                key.len(),
                previous.as_ref().map(Vec::len),
                Some(bytes.len()),
            )?;
            table.insert(key.as_slice(), bytes.as_slice())?;
        }
        write.commit()?;
        Ok(())
    }

    /// Whether this store operation (`None`) or exact Get identity already met
    /// unsupported semantics at this format level. No ACK permission is implied.
    pub fn fetch_evidence_blocked(
        &self,
        account: AccountId,
        store: StoreId,
        copy_id: Option<CopyId>,
    ) -> MailboxResult<bool> {
        let db = self.store.database();
        let read = db.begin_read()?;
        let table = read.open_table(schema::MAILBOX_FETCH_EVIDENCE)?;
        let row = table.get(evidence_key(account, store, copy_id).as_slice())?;
        let Some(row) = row else {
            return Ok(false);
        };
        let row: ClientFetchEvidence = decode_canonical_body(row.value())?;
        if row.account != account || row.store != store || row.copy_id != copy_id {
            return Err(MailboxError::Integrity("fetch evidence ownership"));
        }
        Ok(row.format_level >= hub_core::FORMAT_LEVEL)
    }
}

fn key(account: AccountId, store: StoreId) -> Vec<u8> {
    [account.as_bytes().as_slice(), store.as_bytes().as_slice()].concat()
}

pub(super) fn evidence_key(account: AccountId, store: StoreId, copy_id: Option<CopyId>) -> Vec<u8> {
    let mut result = key(account, store);
    result.push(u8::from(copy_id.is_some()));
    if let Some(id) = copy_id {
        result.extend_from_slice(id.as_bytes());
    }
    result
}
