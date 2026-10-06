//! Only transient reconciliation fingerprints and transactional reference removal; no stored/wire fields.
use super::*;
use hub_core::ids::AccountId;

fn fingerprint<A, O, R>(
    account: AccountId,
    archives: &A,
    attachments: &A,
    outbox: &O,
    revisions: &R,
) -> Result<[u8; 32], ContentPinStoreError>
where
    A: ReadableTable<&'static [u8], &'static [u8]>,
    O: ReadableTable<&'static [u8], &'static [u8]>,
    R: ReadableTable<&'static [u8], &'static [u8]>,
{
    let mut hash = blake3::Hasher::new();
    hash.update(b"hub.dm-pin-source-plan.transient.v1");
    hash.update(account.as_bytes());
    // Every archive write rewrites its usage row (a new record takes the next sequence, a
    // removal lowers the count), so the row and the file audience backfill state stand for the
    // whole archive without reading it (R-STORE-1).
    hash.update(&crate::message_archive::dm_source_revision(
        archives,
        attachments,
    )?);
    hash.update(b"outbox-meta");
    // A store directory has one local identity. Including all meta is conservative: an unrelated change defers cleanup.
    for row in outbox.iter()? {
        let (key, value) = row?;
        hash.update(&(key.value().len() as u64).to_le_bytes());
        hash.update(key.value());
        hash.update(&(value.value().len() as u64).to_le_bytes());
        hash.update(value.value());
    }
    hash.update(b"payload-source");
    for row in revisions.iter()? {
        let (key, value) = row?;
        let bytes = key.value();
        // Existing payload-source key is delivery-id + u32::MAX; retain its encoding exactly.
        if bytes.len() != hub_core::ids::DeliveryId::BYTE_LEN + 4
            || bytes[bytes.len() - 4..] != u32::MAX.to_be_bytes()
        {
            continue;
        }
        hash.update(&(bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
        hash.update(&(value.value().len() as u64).to_le_bytes());
        hash.update(value.value());
    }
    Ok(*hash.finalize().as_bytes())
}
impl ContentPinRepository<'_> {
    pub fn dm_source_fingerprint(
        &self,
        account: AccountId,
    ) -> Result<[u8; 32], ContentPinStoreError> {
        if self
            .store
            .local_identity()?
            .is_none_or(|identity| identity.account_id() != account)
        {
            return Err(ContentPinStoreError::InvalidRecord);
        }
        let read = self.store.database().begin_read()?;
        fingerprint(
            account,
            &read.open_table(schema::MESSAGE_ARCHIVE_USAGE)?,
            &read.open_table(schema::MESSAGE_ARCHIVE_ATTACHMENTS)?,
            &read.open_table(schema::OUTBOX)?,
            &read.open_table(schema::OUTBOX_REVISIONS)?,
        )
    }
    /// Caller holds process content admission exclusively idle while this SYNCHRONOUS write runs.
    /// false means source rows changed: no reference is released; caller retries from a fresh complete scan.
    pub fn remove_dm_references_if_sources_match(
        &self,
        account: AccountId,
        expected: [u8; 32],
        references: &[(ContentId, ContentPinReference)],
        now_ms: u64,
    ) -> Result<bool, ContentPinStoreError> {
        if self
            .store
            .local_identity()?
            .is_none_or(|identity| identity.account_id() != account)
        {
            return Err(ContentPinStoreError::InvalidRecord);
        }
        let write = self.store.database().begin_write()?;
        let actual = fingerprint(
            account,
            &write.open_table(schema::MESSAGE_ARCHIVE_USAGE)?,
            &write.open_table(schema::MESSAGE_ARCHIVE_ATTACHMENTS)?,
            &write.open_table(schema::OUTBOX)?,
            &write.open_table(schema::OUTBOX_REVISIONS)?,
        )?;
        if actual != expected {
            return Ok(false);
        }
        for (content, reference) in references {
            let effective = read_pin_in_write(&write, *content)?
                .map_or(now_ms, |record| now_ms.max(record.last_used_at_ms));
            remove_reference_in_write(
                &write,
                *content,
                reference,
                effective,
                self.store.content_lease_now_ms(),
            )?;
        }
        write.commit()?;
        Ok(true)
    }
}
