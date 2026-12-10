//! The stored DM file audience (R-FRIEND-3): which conversation peers may fetch each DM file
//! from this device. Every archived DM that carries files writes its rows in the transaction
//! that archives it, sent or received, from a packet or a sibling's copy, and its removal takes
//! them along; a fetch reads the rows of one blob hash.
//!
//! The table holds three key spaces: each file's row by blob hash, account and delivery; the
//! same rows by account and delivery, so a removed DM finds its files; and the reindex state a
//! repair leaves when it drops rows it could not trust: the store cannot open the sealed DMs, so
//! hub-app opens them in pages after start
//! ([`MessageArchiveRepository::index_backfilled_attachments`]).

use hub_core::ids::{AccountId, CiphertextBlobHash, ContentId, DeliveryId};
use hub_crypto::LocalMessageDirection;
use redb::{ReadableDatabase, ReadableTable};

use crate::{StoreError, schema};

use super::{
    codec::decode_record,
    keys::{ACCOUNT_BYTES, DELIVERY_BYTES, decode_sequence, delivery_index_key, record_key},
    model::{
        ArchivedAttachmentAudience, ArchivedAttachmentRef, ArchivedMessageBody,
        AttachmentIndexBackfill, MessageArchiveRepository, MessageArchiveStoreError,
    },
    usage::GLOBAL_USAGE_KEY,
};

const AUDIENCE_TAG: u8 = 1;
const REVERSE_TAG: u8 = 2;
const BACKFILL_KEY: &[u8] = &[3];
const HASH_BYTES: usize = CiphertextBlobHash::BYTE_LEN;
const AUDIENCE_KEY_BYTES: usize = 1 + HASH_BYTES + ACCOUNT_BYTES + DELIVERY_BYTES;
const REVERSE_KEY_BYTES: usize = 1 + ACCOUNT_BYTES + DELIVERY_BYTES + HASH_BYTES;
const AUDIENCE_VALUE_BYTES: usize = ACCOUNT_BYTES + ContentId::BYTE_LEN + 8 + 1;

fn audience_key(
    hash: CiphertextBlobHash,
    account_id: AccountId,
    delivery: [u8; DELIVERY_BYTES],
) -> [u8; AUDIENCE_KEY_BYTES] {
    let mut key = [0; AUDIENCE_KEY_BYTES];
    key[0] = AUDIENCE_TAG;
    key[1..1 + HASH_BYTES].copy_from_slice(hash.as_bytes());
    key[1 + HASH_BYTES..1 + HASH_BYTES + ACCOUNT_BYTES].copy_from_slice(account_id.as_bytes());
    key[1 + HASH_BYTES + ACCOUNT_BYTES..].copy_from_slice(&delivery);
    key
}

fn reverse_key(
    account_id: AccountId,
    delivery: [u8; DELIVERY_BYTES],
    hash: [u8; HASH_BYTES],
) -> [u8; REVERSE_KEY_BYTES] {
    let mut key = [0; REVERSE_KEY_BYTES];
    key[0] = REVERSE_TAG;
    key[1..1 + ACCOUNT_BYTES].copy_from_slice(account_id.as_bytes());
    key[1 + ACCOUNT_BYTES..1 + ACCOUNT_BYTES + DELIVERY_BYTES].copy_from_slice(&delivery);
    key[1 + ACCOUNT_BYTES + DELIVERY_BYTES..].copy_from_slice(&hash);
    key
}

/// An audience row of the table: whose archive holds the DM, and who may fetch which file.
pub(crate) struct AudienceRow {
    pub(crate) account_id: AccountId,
    pub(crate) audience: ArchivedAttachmentAudience,
}

/// Decodes an audience row, `None` for a row of another key space.
pub(crate) fn decode_audience_row(
    key: &[u8],
    value: &[u8],
) -> Result<Option<AudienceRow>, MessageArchiveStoreError> {
    if key.first() != Some(&AUDIENCE_TAG) {
        return Ok(None);
    }
    if key.len() != AUDIENCE_KEY_BYTES || value.len() != AUDIENCE_VALUE_BYTES {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let invalid = |_| MessageArchiveStoreError::InvalidRecord;
    let account_id = AccountId::from_bytes(
        key[1 + HASH_BYTES..1 + HASH_BYTES + ACCOUNT_BYTES]
            .try_into()
            .map_err(invalid)?,
    );
    let delivery_id = DeliveryId::from_bytes(
        key[1 + HASH_BYTES + ACCOUNT_BYTES..]
            .try_into()
            .map_err(invalid)?,
    );
    let peer_account_id =
        AccountId::from_bytes(value[..ACCOUNT_BYTES].try_into().map_err(invalid)?);
    let content_end = ACCOUNT_BYTES + ContentId::BYTE_LEN;
    let content_id = ContentId::from_bytes(
        value[ACCOUNT_BYTES..content_end]
            .try_into()
            .map_err(invalid)?,
    );
    let ciphertext_bytes = u64::from_be_bytes(
        value[content_end..content_end + 8]
            .try_into()
            .map_err(invalid)?,
    );
    let direction = match value[content_end + 8] {
        1 => LocalMessageDirection::Incoming,
        2 => LocalMessageDirection::Outgoing,
        _ => return Err(MessageArchiveStoreError::InvalidRecord),
    };
    if account_id == peer_account_id {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    Ok(Some(AudienceRow {
        account_id,
        audience: ArchivedAttachmentAudience {
            peer_account_id,
            delivery_id,
            direction,
            content_id,
            ciphertext_bytes,
        },
    }))
}

/// Whether `key` is a reverse row, and the audience key it mirrors.
pub(super) fn reverse_row_audience_key(
    key: &[u8],
) -> Result<Option<Vec<u8>>, MessageArchiveStoreError> {
    if key.first() != Some(&REVERSE_TAG) {
        return Ok(None);
    }
    if key.len() != REVERSE_KEY_BYTES {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let account_end = 1 + ACCOUNT_BYTES;
    let delivery_end = account_end + DELIVERY_BYTES;
    let mut mirrored = Vec::with_capacity(AUDIENCE_KEY_BYTES);
    mirrored.push(AUDIENCE_TAG);
    mirrored.extend_from_slice(&key[delivery_end..]);
    mirrored.extend_from_slice(&key[1..account_end]);
    mirrored.extend_from_slice(&key[account_end..delivery_end]);
    Ok(Some(mirrored))
}

/// The reverse key that mirrors an audience key of the right length.
pub(super) fn audience_row_reverse_key(key: &[u8]) -> Option<Vec<u8>> {
    if key.len() != AUDIENCE_KEY_BYTES || key.first() != Some(&AUDIENCE_TAG) {
        return None;
    }
    let hash_end = 1 + HASH_BYTES;
    let mut mirrored = Vec::with_capacity(REVERSE_KEY_BYTES);
    mirrored.push(REVERSE_TAG);
    mirrored.extend_from_slice(&key[hash_end..]);
    mirrored.extend_from_slice(&key[1..hash_end]);
    Some(mirrored)
}

/// Writes the audience rows of one archived DM's files.
pub(super) fn insert_attachment_rows_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    peer_account_id: AccountId,
    delivery_id: DeliveryId,
    direction: LocalMessageDirection,
    attachments: &[ArchivedAttachmentRef],
) -> Result<(), MessageArchiveStoreError> {
    if attachments.is_empty() {
        return Ok(());
    }
    let mut table = write.open_table(schema::MESSAGE_ARCHIVE_ATTACHMENTS)?;
    for attachment in attachments {
        let mut value = Vec::with_capacity(AUDIENCE_VALUE_BYTES);
        value.extend_from_slice(peer_account_id.as_bytes());
        value.extend_from_slice(attachment.content_id.as_bytes());
        value.extend_from_slice(&attachment.ciphertext_bytes.to_be_bytes());
        value.push(match direction {
            LocalMessageDirection::Incoming => 1,
            LocalMessageDirection::Outgoing => 2,
        });
        let delivery = *delivery_id.as_bytes();
        table.insert(
            audience_key(attachment.ciphertext_blob_hash, account_id, delivery).as_slice(),
            value.as_slice(),
        )?;
        crate::pins::dm_cleanup::archive_ref(
            write,
            account_id,
            delivery_id,
            attachment.ciphertext_blob_hash,
            attachment.content_id,
            direction,
        )?;
        table.insert(
            reverse_key(
                account_id,
                delivery,
                *attachment.ciphertext_blob_hash.as_bytes(),
            )
            .as_slice(),
            b"".as_slice(),
        )?;
    }
    Ok(())
}

/// The ciphertext bytes the archived files of one DM declare. Reads only that DM's reverse rows.
pub(super) fn delivery_attachment_bytes_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    delivery_id: DeliveryId,
) -> Result<u64, MessageArchiveStoreError> {
    let table = write.open_table(schema::MESSAGE_ARCHIVE_ATTACHMENTS)?;
    delivery_attachment_bytes(&table, account_id, delivery_id)
}

/// [`delivery_attachment_bytes_in_write`] over any view of the attachments table.
pub(super) fn delivery_attachment_bytes(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    account_id: AccountId,
    delivery_id: DeliveryId,
) -> Result<u64, MessageArchiveStoreError> {
    let delivery = *delivery_id.as_bytes();
    let start = reverse_key(account_id, delivery, [0; HASH_BYTES]);
    let end = reverse_key(account_id, delivery, [u8::MAX; HASH_BYTES]);
    let mut total = 0_u64;
    for row in table.range(start.as_slice()..=end.as_slice())? {
        let (key, _) = row?;
        let hash: [u8; HASH_BYTES] = key.value()[1 + ACCOUNT_BYTES + DELIVERY_BYTES..]
            .try_into()
            .map_err(|_| MessageArchiveStoreError::InvalidRecord)?;
        let audience = audience_key(CiphertextBlobHash::from_bytes(hash), account_id, delivery);
        if let Some(value) = table.get(audience.as_slice())? {
            let stored = value.value();
            if stored.len() != AUDIENCE_VALUE_BYTES {
                return Err(MessageArchiveStoreError::InvalidRecord);
            }
            let content_end = ACCOUNT_BYTES + ContentId::BYTE_LEN;
            let bytes = u64::from_be_bytes(
                stored[content_end..content_end + 8]
                    .try_into()
                    .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
            );
            total = total
                .checked_add(bytes)
                .ok_or(MessageArchiveStoreError::Corrupt(
                    "archive attachment size overflow",
                ))?;
        }
    }
    Ok(total)
}

/// Removes the audience rows of one DM's files.
pub(super) fn remove_attachment_rows_in_write(
    write: &redb::WriteTransaction,
    account_id: AccountId,
    delivery_id: DeliveryId,
) -> Result<(), MessageArchiveStoreError> {
    let delivery = *delivery_id.as_bytes();
    let mut table = write.open_table(schema::MESSAGE_ARCHIVE_ATTACHMENTS)?;
    let start = reverse_key(account_id, delivery, [0; HASH_BYTES]);
    let end = reverse_key(account_id, delivery, [u8::MAX; HASH_BYTES]);
    let mut hashes = Vec::new();
    for row in table.range(start.as_slice()..=end.as_slice())? {
        let (key, _) = row?;
        let hash: [u8; HASH_BYTES] = key.value()[1 + ACCOUNT_BYTES + DELIVERY_BYTES..]
            .try_into()
            .map_err(|_| MessageArchiveStoreError::InvalidRecord)?;
        hashes.push(hash);
    }
    for hash in hashes {
        table.remove(reverse_key(account_id, delivery, hash).as_slice())?;
        let audience_key = audience_key(CiphertextBlobHash::from_bytes(hash), account_id, delivery);
        let removed = table
            .remove(audience_key.as_slice())?
            .map(|value| value.value().to_vec());
        if let Some(removed) = removed
            && let Some(row) = decode_audience_row(&audience_key, &removed)?
        {
            crate::pins::dm_cleanup::archive_removed(
                write,
                account_id,
                delivery_id,
                CiphertextBlobHash::from_bytes(hash),
                row.audience.content_id,
                row.audience.direction,
            )?;
        }
    }
    Ok(())
}

pub(super) fn load_backfill(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
) -> Result<Option<AttachmentIndexBackfill>, MessageArchiveStoreError> {
    let Some(value) = table.get(BACKFILL_KEY)? else {
        return Ok(None);
    };
    let value = value.value();
    if value.len() != 16 {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let backfill = AttachmentIndexBackfill {
        after_seq: u64::from_be_bytes(
            value[..8]
                .try_into()
                .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
        ),
        through_seq: u64::from_be_bytes(
            value[8..]
                .try_into()
                .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
        ),
    };
    if backfill.after_seq >= backfill.through_seq {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    Ok(Some(backfill))
}

/// Records how far the backfill went; `None`, or a backfill with nothing left, ends it.
pub(super) fn persist_backfill_in_write(
    write: &redb::WriteTransaction,
    backfill: Option<AttachmentIndexBackfill>,
) -> Result<(), MessageArchiveStoreError> {
    let mut table = write.open_table(schema::MESSAGE_ARCHIVE_ATTACHMENTS)?;
    match backfill.filter(|backfill| backfill.after_seq < backfill.through_seq) {
        Some(backfill) => {
            let mut value = [0; 16];
            value[..8].copy_from_slice(&backfill.after_seq.to_be_bytes());
            value[8..].copy_from_slice(&backfill.through_seq.to_be_bytes());
            table.insert(BACKFILL_KEY, value.as_slice())?;
        }
        None => {
            table.remove(BACKFILL_KEY)?;
        }
    }
    Ok(())
}

/// Bytes that change with every archive write that can add or drop a DM file reference: the
/// usage row, which every admission and removal rewrites, and the backfill state. Content pin
/// reconciliation compares them before and after its plan instead of reading the archive.
pub(crate) fn dm_source_revision(
    usage: &impl ReadableTable<&'static [u8], &'static [u8]>,
    attachments: &impl ReadableTable<&'static [u8], &'static [u8]>,
) -> Result<Vec<u8>, StoreError> {
    let mut revision = Vec::new();
    if let Some(value) = usage.get(GLOBAL_USAGE_KEY)? {
        revision.extend_from_slice(value.value());
    }
    revision.push(0xFE);
    if let Some(value) = usage.get(super::local_clear::REVISION_KEY)? {
        revision.extend_from_slice(value.value());
    }
    revision.push(0xFF);
    if let Some(value) = attachments.get(BACKFILL_KEY)? {
        revision.extend_from_slice(value.value());
    }
    Ok(revision)
}

/// Whether `key` is the backfill row.
pub(super) fn is_backfill_key(key: &[u8]) -> bool {
    key == BACKFILL_KEY
}

impl MessageArchiveRepository<'_> {
    /// Who may fetch the DM file `hash` from `account_id`'s device: the conversation peer of
    /// every archived DM that carries it, with the file's identity as that DM names it. Reads
    /// the rows of this one hash.
    pub fn attachment_audience(
        &self,
        account_id: AccountId,
        hash: CiphertextBlobHash,
    ) -> Result<Vec<ArchivedAttachmentAudience>, MessageArchiveStoreError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::MESSAGE_ARCHIVE_ATTACHMENTS)?;
        let start = audience_key(hash, account_id, [0; DELIVERY_BYTES]);
        let end = audience_key(hash, account_id, [u8::MAX; DELIVERY_BYTES]);
        let mut audience = Vec::new();
        let deliveries = read.open_table(schema::MESSAGE_ARCHIVE_DELIVERIES)?;
        let cleared = read.open_table(schema::MESSAGE_ARCHIVE_LOCAL_CLEARS)?;
        for row in table.range(start.as_slice()..=end.as_slice())? {
            let (key, value) = row?;
            if let Some(row) = decode_audience_row(key.value(), value.value())? {
                let seq = deliveries
                    .get(delivery_index_key(account_id, row.audience.delivery_id).as_slice())?
                    .map(|value| decode_sequence(value.value()))
                    .transpose()?;
                let cut = super::local_clear::boundary(
                    &cleared,
                    account_id,
                    row.audience.peer_account_id,
                )?
                .through_seq;
                if seq.is_some_and(|seq| seq > cut) {
                    audience.push(row.audience);
                }
            }
        }
        Ok(audience)
    }

    /// The DMs a repair left whose files the audience index does not hold again yet; `None`
    /// once every archived DM is indexed.
    pub fn attachment_index_backfill(
        &self,
    ) -> Result<Option<AttachmentIndexBackfill>, MessageArchiveStoreError> {
        let read = self.store.database().begin_read()?;
        load_backfill(&read.open_table(schema::MESSAGE_ARCHIVE_ATTACHMENTS)?)
    }

    /// Indexes the files of DMs a backfill page opened and moves the backfill from `from` to
    /// `scanned_through`, in one write. `messages` are the DMs of that page that carry files,
    /// by delivery; a DM no longer archived is skipped. When another step already moved the
    /// backfill past `from`, nothing is written. Returns what is left, `None` when done.
    pub fn index_backfilled_attachments(
        &self,
        account_id: AccountId,
        from: AttachmentIndexBackfill,
        scanned_through: u64,
        messages: &[(DeliveryId, Vec<ArchivedAttachmentRef>)],
    ) -> Result<Option<AttachmentIndexBackfill>, MessageArchiveStoreError> {
        if scanned_through <= from.after_seq {
            return Err(MessageArchiveStoreError::InvalidCursor);
        }
        let write = crate::durable_write(&self.store.database())?;
        let current = load_backfill(&write.open_table(schema::MESSAGE_ARCHIVE_ATTACHMENTS)?)?;
        if current != Some(from) {
            return Ok(current);
        }
        for (delivery_id, attachments) in messages {
            let archived = {
                let deliveries = write.open_table(schema::MESSAGE_ARCHIVE_DELIVERIES)?;
                let Some(sequence) =
                    deliveries.get(delivery_index_key(account_id, *delivery_id).as_slice())?
                else {
                    continue;
                };
                let archive_seq = decode_sequence(sequence.value())?;
                let records = write.open_table(schema::MESSAGE_ARCHIVE_RECORDS)?;
                let record = records
                    .get(record_key(account_id, archive_seq).as_slice())?
                    .ok_or(MessageArchiveStoreError::Corrupt(
                        "delivery index record is missing",
                    ))?;
                decode_record(account_id, archive_seq, record.value())?
            };
            if archived.body() != ArchivedMessageBody::Attachments {
                continue;
            }
            insert_attachment_rows_in_write(
                &write,
                account_id,
                archived.peer_account_id(),
                *delivery_id,
                archived.direction(),
                attachments,
            )?;
        }
        let next = AttachmentIndexBackfill {
            after_seq: scanned_through.min(from.through_seq),
            through_seq: from.through_seq,
        };
        let next = (next.after_seq < next.through_seq).then_some(next);
        persist_backfill_in_write(&write, next)?;
        write.commit()?;
        Ok(next)
    }
}
