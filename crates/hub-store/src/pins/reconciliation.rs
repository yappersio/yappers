//! Cross-store consistency is local derived state, not file-read authority. Dirty transitions
//! commit with pin writes. A clean session retains per-file checks; a crash starts a paged audit
//! under a new verification epoch, making unchecked files unavailable until checked individually.
use super::*;

const META: &[u8] = &[0];
const FULL: &[u8] = &[1];
const SEQUENCE: &[u8] = &[2];
const DIRTY: u8 = 3;
const VERIFIED: u8 = 4;
const DIRTY_CURSOR: &[u8] = &[5];
const PAGE: usize = 64;
fn key(kind: u8, content: ContentId) -> Vec<u8> {
    [vec![kind], content.as_bytes().to_vec()].concat()
}
fn invalid() -> ContentPinStoreError {
    ContentPinStoreError::InvalidRecord
}
fn metadata(value: Option<&[u8]>) -> Result<(bool, u64), ContentPinStoreError> {
    match value {
        None => Ok((false, 1)),
        Some(value) if value.len() == 10 && value[0] == 1 && value[1] <= 1 => Ok((
            value[1] == 1,
            u64::from_be_bytes(value[2..].try_into().unwrap()),
        )),
        _ => Err(invalid()),
    }
}
fn meta_value(clean: bool, epoch: u64) -> Vec<u8> {
    [vec![1, u8::from(clean)], epoch.to_be_bytes().to_vec()].concat()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentPinTransition {
    pub content_id: ContentId,
    pub sequence: u64,
    pub revision: u64,
    pub hash: CiphertextBlobHash,
}
impl ContentPinTransition {
    fn value(&self) -> Vec<u8> {
        [
            vec![1],
            self.sequence.to_be_bytes().to_vec(),
            self.revision.to_be_bytes().to_vec(),
            self.hash.as_bytes().to_vec(),
        ]
        .concat()
    }
    fn decode(key: &[u8], value: &[u8]) -> Result<Self, ContentPinStoreError> {
        if key.len() != 33 || key[0] != DIRTY || value.len() != 49 || value[0] != 1 {
            return Err(invalid());
        }
        Ok(Self {
            content_id: ContentId::from_bytes(key[1..].try_into().unwrap()),
            sequence: u64::from_be_bytes(value[1..9].try_into().unwrap()),
            revision: u64::from_be_bytes(value[9..17].try_into().unwrap()),
            hash: CiphertextBlobHash::from_bytes(value[17..49].try_into().unwrap()),
        })
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentPinAuditCursor {
    pub phase: u8,
    pub cursor: Vec<u8>,
}
impl ContentPinAuditCursor {
    fn encode(&self) -> Vec<u8> {
        [vec![1, self.phase], self.cursor.clone()].concat()
    }
    fn decode(value: &[u8]) -> Result<Self, ContentPinStoreError> {
        // Phases: 0 pins, 1 blob-store pins, 2 blob inventory, 3 Space custody (SD-1).
        if value.len() < 2 || value[0] != 1 || value[1] > 3 || ![0, 32].contains(&(value.len() - 2))
        {
            return Err(invalid());
        }
        Ok(Self {
            phase: value[1],
            cursor: value[2..].to_vec(),
        })
    }
}

fn enqueue(
    write: &redb::WriteTransaction,
    content: ContentId,
    revision: u64,
    hash: CiphertextBlobHash,
    only_if_missing: bool,
) -> Result<(), ContentPinStoreError> {
    let mut table = write.open_table(schema::CONTENT_PIN_RECONCILIATION)?;
    let dirty = key(DIRTY, content);
    if only_if_missing && table.get(dirty.as_slice())?.is_some() {
        return Ok(());
    }
    let old = table
        .get(SEQUENCE)?
        .map(|v| v.value().try_into().map(u64::from_be_bytes))
        .transpose()
        .map_err(|_| invalid())?
        .unwrap_or(0);
    let next = old.checked_add(1).ok_or_else(invalid)?;
    table.insert(SEQUENCE, next.to_be_bytes().as_slice())?;
    table.insert(
        dirty.as_slice(),
        ContentPinTransition {
            content_id: content,
            sequence: next,
            revision,
            hash,
        }
        .value()
        .as_slice(),
    )?;
    table.remove(key(VERIFIED, content).as_slice())?;
    Ok(())
}
fn verified(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    record: &ContentPinRecord,
) -> Result<bool, ContentPinStoreError> {
    if table
        .get(key(DIRTY, record.content_id).as_slice())?
        .is_some()
    {
        return Ok(false);
    }
    let epoch = metadata(table.get(META)?.as_ref().map(|v| v.value()))?.1;
    let Some(value) = table.get(key(VERIFIED, record.content_id).as_slice())? else {
        return Ok(false);
    };
    let value = value.value();
    if value.len() != 49 || value[0] != 1 {
        return Err(invalid());
    }
    Ok(value[1..9] == epoch.to_be_bytes()
        && value[9..41] == *record.hash.as_bytes()
        && value[41..49] == record.ciphertext_bytes.to_be_bytes())
}
pub(crate) fn note_pin_write(
    write: &redb::WriteTransaction,
    old: Option<&ContentPinRecord>,
    new: Option<&ContentPinRecord>,
) -> Result<(), ContentPinStoreError> {
    let Some(record) = new.or(old) else {
        return Ok(());
    };
    let desired = |record: &ContentPinRecord| {
        (
            record.hash,
            record.ciphertext_bytes,
            record.has_live_reference(record.last_used_at_ms),
        )
    };
    let table = write.open_table(schema::CONTENT_PIN_RECONCILIATION)?;
    let dirty = table
        .get(key(DIRTY, record.content_id).as_slice())?
        .is_some();
    let needs_check = new.is_some_and(|record| record.has_live_reference(record.last_used_at_ms))
        && !verified(&table, record)?;
    drop(table);
    if old.map(desired) != new.map(desired) || dirty || needs_check {
        enqueue(
            write,
            record.content_id,
            new.map_or(0, |record| record.revision),
            record.hash,
            false,
        )?;
    }
    Ok(())
}
pub(crate) fn initialize(write: &redb::WriteTransaction) -> Result<(), StoreError> {
    write
        .open_table(schema::CONTENT_PIN_RECONCILIATION)?
        .insert(META, meta_value(true, 1).as_slice())?;
    Ok(())
}

impl ContentPinRepository<'_> {
    pub fn begin_reconciliation_session(
        &self,
        blobs_were_clean: bool,
    ) -> Result<bool, ContentPinStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        {
            let mut table = write.open_table(schema::CONTENT_PIN_RECONCILIATION)?;
            let (clean, mut epoch) = metadata(table.get(META)?.as_ref().map(|v| v.value()))?;
            if (!clean || !blobs_were_clean) && table.get(FULL)?.is_none() {
                epoch = epoch.checked_add(1).ok_or_else(invalid)?;
                table.insert(
                    FULL,
                    ContentPinAuditCursor {
                        phase: 0,
                        cursor: Vec::new(),
                    }
                    .encode()
                    .as_slice(),
                )?;
            }
            table.insert(META, meta_value(false, epoch).as_slice())?;
        }
        write.commit()?;
        self.reconciliation_pending()
    }
    pub fn finish_reconciliation_session(&self) -> Result<(), ContentPinStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        {
            let mut table = write.open_table(schema::CONTENT_PIN_RECONCILIATION)?;
            let (_, epoch) = metadata(table.get(META)?.as_ref().map(|v| v.value()))?;
            table.insert(META, meta_value(true, epoch).as_slice())?;
        }
        write.commit()?;
        Ok(())
    }
    pub fn reconciliation_pending(&self) -> Result<bool, ContentPinStoreError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::CONTENT_PIN_RECONCILIATION)?;
        Ok(table.get(FULL)?.is_some()
            || table
                .range(&[7][..]..&[8][..])?
                .next()
                .transpose()?
                .is_some()
            || table
                .range(&[DIRTY][..]..&[DIRTY + 1][..])?
                .next()
                .transpose()?
                .is_some())
    }
    pub fn content_pin_verified(
        &self,
        record: &ContentPinRecord,
    ) -> Result<bool, ContentPinStoreError> {
        let read = self.store.database().begin_read()?;
        verified(
            &read.open_table(schema::CONTENT_PIN_RECONCILIATION)?,
            record,
        )
    }
    pub fn record_blob_pin_transition(
        &self,
        content: ContentId,
        hint: CiphertextBlobHash,
    ) -> Result<(), ContentPinStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        let revision = read_pin_in_write(&write, content)?.map_or(0, |record| record.revision);
        enqueue(&write, content, revision, hint, false)?;
        write.commit()?;
        Ok(())
    }
    pub fn enqueue_content_pin_check(
        &self,
        content: ContentId,
        hint: CiphertextBlobHash,
    ) -> Result<(), ContentPinStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        let revision = read_pin_in_write(&write, content)?.map_or(0, |record| record.revision);
        enqueue(&write, content, revision, hint, true)?;
        write.commit()?;
        Ok(())
    }
    pub fn pending_pin_transitions(
        &self,
    ) -> Result<Vec<ContentPinTransition>, ContentPinStoreError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::CONTENT_PIN_RECONCILIATION)?;
        let cursor = table.get(DIRTY_CURSOR)?.map(|v| v.value().to_vec());
        let from = cursor.map_or(vec![DIRTY], |mut value| {
            value.push(0);
            value
        });
        let mut page = table
            .range(from.as_slice()..&[DIRTY + 1][..])?
            .take(PAGE)
            .map(|row| {
                let (k, v) = row?;
                ContentPinTransition::decode(k.value(), v.value())
            })
            .collect::<Result<Vec<_>, _>>()?;
        if page.is_empty() {
            page = table
                .range(&[DIRTY][..]..&[DIRTY + 1][..])?
                .take(PAGE)
                .map(|row| {
                    let (k, v) = row?;
                    ContentPinTransition::decode(k.value(), v.value())
                })
                .collect::<Result<Vec<_>, _>>()?;
        }
        Ok(page)
    }
    pub fn advance_pin_transition_cursor(
        &self,
        last: ContentId,
    ) -> Result<(), ContentPinStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        write
            .open_table(schema::CONTENT_PIN_RECONCILIATION)?
            .insert(DIRTY_CURSOR, key(DIRTY, last).as_slice())?;
        write.commit()?;
        Ok(())
    }
    pub fn transition_is_current(
        &self,
        transition: &ContentPinTransition,
    ) -> Result<bool, ContentPinStoreError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::CONTENT_PIN_RECONCILIATION)?;
        Ok(table
            .get(key(DIRTY, transition.content_id).as_slice())?
            .is_some_and(|value| value.value() == transition.value()))
    }
    /// Caller holds the blob pin-write guard and a checked complete-blob lease.
    pub fn confirm_content_pin(
        &self,
        content: ContentId,
        revision: u64,
        hash: CiphertextBlobHash,
        size: u64,
        now_ms: u64,
    ) -> Result<bool, ContentPinStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        let Some(record) = read_pin_in_write(&write, content)? else {
            return Ok(false);
        };
        if record.revision != revision
            || record.hash != hash
            || record.ciphertext_bytes != size
            || !record.has_live_reference(now_ms)
            || physical_claim_exists_in_write(&write, hash)?
        {
            return Ok(false);
        }
        {
            let mut table = write.open_table(schema::CONTENT_PIN_RECONCILIATION)?;
            let epoch = metadata(table.get(META)?.as_ref().map(|v| v.value()))?.1;
            let value = [
                vec![1],
                epoch.to_be_bytes().to_vec(),
                hash.as_bytes().to_vec(),
                size.to_be_bytes().to_vec(),
            ]
            .concat();
            table.insert(key(VERIFIED, content).as_slice(), value.as_slice())?;
            table.remove(key(DIRTY, content).as_slice())?;
        }
        write.commit()?;
        Ok(true)
    }
    /// Caller holds the blob pin-write guard and has just confirmed its named pin absent.
    pub fn confirm_content_pin_absent(
        &self,
        content: ContentId,
        revision: Option<u64>,
        now_ms: u64,
    ) -> Result<bool, ContentPinStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        let record = read_pin_in_write(&write, content)?;
        if record.as_ref().map(|record| record.revision) != revision
            || record
                .as_ref()
                .is_some_and(|record| record.has_live_reference(now_ms))
        {
            return Ok(false);
        }
        {
            let mut table = write.open_table(schema::CONTENT_PIN_RECONCILIATION)?;
            table.remove(key(DIRTY, content).as_slice())?;
            table.remove(key(VERIFIED, content).as_slice())?;
        }
        write.commit()?;
        Ok(true)
    }
    /// Drop missing/partial backing only while the exact dirty source snapshot still stands.
    pub fn clear_unbacked_pin_if_current(
        &self,
        transition: &ContentPinTransition,
        now_ms: u64,
        expired_only: bool,
    ) -> Result<bool, ContentPinStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        if write
            .open_table(schema::CONTENT_PIN_RECONCILIATION)?
            .get(key(DIRTY, transition.content_id).as_slice())?
            .is_none_or(|value| value.value() != transition.value())
        {
            return Ok(false);
        }
        let Some(record) = read_pin_in_write(&write, transition.content_id)? else {
            return Ok(true);
        };
        if record.revision != transition.revision {
            return Ok(false);
        }
        for reference in record.references.iter().filter(|reference| {
            !expired_only
                || reference
                    .expires_at_ms
                    .is_some_and(|expiry| expiry <= now_ms)
        }) {
            remove_reference_in_write(
                &write,
                record.content_id,
                reference,
                now_ms.max(record.last_used_at_ms),
                self.store.content_lease_now_ms(),
            )?;
        }
        write.commit()?;
        Ok(true)
    }
    pub fn request_content_pin_audit(&self) -> Result<(), ContentPinStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        {
            let mut table = write.open_table(schema::CONTENT_PIN_RECONCILIATION)?;
            if table.get(FULL)?.is_none() {
                let (clean, epoch) = metadata(table.get(META)?.as_ref().map(|v| v.value()))?;
                table.insert(
                    META,
                    meta_value(clean, epoch.checked_add(1).ok_or_else(invalid)?).as_slice(),
                )?;
                table.insert(
                    FULL,
                    ContentPinAuditCursor {
                        phase: 0,
                        cursor: Vec::new(),
                    }
                    .encode()
                    .as_slice(),
                )?;
            }
        }
        write.commit()?;
        Ok(())
    }
    /// SD-1: the blob store was replaced (moved aside, removed): no verified mark of any epoch
    /// so far stands for bytes on disk any more. Starts a new epoch and the audit from its first
    /// phase, even over an audit still under way, so every pin and Space owner is checked against
    /// the new store.
    pub fn restart_content_pin_audit_for_new_blob_store(&self) -> Result<(), ContentPinStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        {
            let mut table = write.open_table(schema::CONTENT_PIN_RECONCILIATION)?;
            let (clean, epoch) = metadata(table.get(META)?.as_ref().map(|v| v.value()))?;
            table.insert(
                META,
                meta_value(clean, epoch.checked_add(1).ok_or_else(invalid)?).as_slice(),
            )?;
            table.insert(
                FULL,
                ContentPinAuditCursor {
                    phase: 0,
                    cursor: Vec::new(),
                }
                .encode()
                .as_slice(),
            )?;
        }
        write.commit()?;
        Ok(())
    }
    pub fn content_pin_audit_cursor(
        &self,
    ) -> Result<Option<ContentPinAuditCursor>, ContentPinStoreError> {
        let read = self.store.database().begin_read()?;
        read.open_table(schema::CONTENT_PIN_RECONCILIATION)?
            .get(FULL)?
            .map(|v| ContentPinAuditCursor::decode(v.value()))
            .transpose()
    }
    pub fn advance_content_pin_audit(
        &self,
        expected: &ContentPinAuditCursor,
        next: Option<&ContentPinAuditCursor>,
    ) -> Result<bool, ContentPinStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        {
            let mut table = write.open_table(schema::CONTENT_PIN_RECONCILIATION)?;
            if table
                .get(FULL)?
                .is_none_or(|value| value.value() != expected.encode())
            {
                return Ok(false);
            }
            if let Some(next) = next {
                table.insert(FULL, next.encode().as_slice())?;
            } else {
                table.remove(FULL)?;
            }
        }
        write.commit()?;
        Ok(true)
    }
    pub fn page(
        &self,
        after: Option<ContentId>,
        limit: usize,
    ) -> Result<(Vec<ContentPinRecord>, Option<ContentId>), ContentPinStoreError> {
        let limit = limit.clamp(1, PAGE);
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::CONTENT_PINS)?;
        let mut from = after.map_or(Vec::new(), |id| id.as_bytes().to_vec());
        if after.is_some() {
            from.push(0);
        }
        let mut records = table
            .range(from.as_slice()..)?
            .take(limit + 1)
            .map(|row| {
                let (k, v) = row?;
                #[cfg(any(test, feature = "test-support"))]
                inventory_row_for_test();
                decode_pin(decode_content_key(k.value())?, v.value())
            })
            .collect::<Result<Vec<_>, _>>()?;
        let more = records.len() > limit;
        records.truncate(limit);
        let next = more.then(|| records.last().unwrap().content_id);
        Ok((records, next))
    }
}

const SCOPED: u8 = 7;
const SCOPED_CURSOR: &[u8] = &[8];
const SCOPED_WITNESS: u8 = 9;
fn scoped_value(job: &ContentPinTransition) -> Vec<u8> {
    [
        vec![1],
        job.sequence.to_be_bytes().to_vec(),
        job.hash.as_bytes().to_vec(),
    ]
    .concat()
}
fn queue_scoped(
    table: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    content: ContentId,
    hash: CiphertextBlobHash,
) -> Result<(), StoreError> {
    let previous = table
        .get(SEQUENCE)?
        .map(|v| v.value().try_into().map(u64::from_be_bytes))
        .transpose()
        .map_err(|_| StoreError::Corrupt("pin transition sequence"))?
        .unwrap_or(0);
    let sequence = previous
        .checked_add(1)
        .ok_or(StoreError::Corrupt("pin transition sequence exhausted"))?;
    table.insert(SEQUENCE, sequence.to_be_bytes().as_slice())?;
    table.insert(
        key(SCOPED, content).as_slice(),
        scoped_value(&ContentPinTransition {
            content_id: content,
            sequence,
            revision: 0,
            hash,
        })
        .as_slice(),
    )?;
    Ok(())
}
pub(crate) fn note_scoped_owner(
    write: &redb::WriteTransaction,
    hash: CiphertextBlobHash,
    owner: &crate::PhysicalBlobOwner,
    inserted: bool,
) -> Result<(), StoreError> {
    let content = match owner.kind {
        crate::PhysicalBlobOwnerKind::ScopedAttachment(id)
        | crate::PhysicalBlobOwnerKind::ScopedAttachmentCopy(id)
        | crate::PhysicalBlobOwnerKind::ScopedAttachmentMirror(id) => id,
        _ => return Ok(()),
    };
    let mut table = write.open_table(schema::CONTENT_PIN_RECONCILIATION)?;
    let stable = table
        .get(key(SCOPED_WITNESS, content).as_slice())?
        .is_some_and(|value| {
            value.value().len() == 41
                && value.value()[0] == 1
                && value.value()[1..33] == *hash.as_bytes()
        });
    if inserted && stable {
        table.remove(key(SCOPED, content).as_slice())?;
    } else {
        queue_scoped(&mut table, content, hash)?;
    }
    Ok(())
}
fn scoped_owned(
    write: &redb::WriteTransaction,
    content: ContentId,
    hash: CiphertextBlobHash,
) -> Result<bool, ContentPinStoreError> {
    for kind in [
        crate::PhysicalBlobOwnerKind::ScopedAttachment(content),
        crate::PhysicalBlobOwnerKind::ScopedAttachmentCopy(content),
        crate::PhysicalBlobOwnerKind::ScopedAttachmentMirror(content),
    ] {
        if crate::physical_blobs::transaction::has_exact_owner_in_write(
            write,
            PhysicalBlobKey::from_bytes(*hash.as_bytes()),
            &crate::PhysicalBlobOwner { kind },
        )? {
            return Ok(true);
        }
    }
    Ok(false)
}
impl ContentPinRepository<'_> {
    pub fn record_scoped_pin_transition(
        &self,
        content: ContentId,
        hash: CiphertextBlobHash,
    ) -> Result<(), ContentPinStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        // A conflicting transient tag must not replace the durable owner's repair target.
        // Keep the current queued/witness hash when that exact source owner still exists.
        let mut desired = hash;
        {
            let table = write.open_table(schema::CONTENT_PIN_RECONCILIATION)?;
            for (kind, offset) in [(SCOPED, 9), (SCOPED_WITNESS, 1)] {
                if let Some(value) = table.get(key(kind, content).as_slice())? {
                    let value = value.value();
                    if value.len() != 41 || value[0] != 1 {
                        return Err(invalid());
                    }
                    let candidate = CiphertextBlobHash::from_bytes(
                        value[offset..offset + 32].try_into().unwrap(),
                    );
                    if scoped_owned(&write, content, candidate)? {
                        desired = candidate;
                        break;
                    }
                }
            }
        }
        {
            let mut table = write.open_table(schema::CONTENT_PIN_RECONCILIATION)?;
            table.remove(key(SCOPED_WITNESS, content).as_slice())?;
            queue_scoped(&mut table, content, desired)?;
        }
        write.commit()?;
        Ok(())
    }
    /// Called under the blob pin lock after its exact verified tag is durable.
    pub fn record_scoped_pin_result(
        &self,
        content: ContentId,
        hash: CiphertextBlobHash,
        size: Option<u64>,
    ) -> Result<(), ContentPinStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        let owned = scoped_owned(&write, content, hash)?;
        {
            let mut table = write.open_table(schema::CONTENT_PIN_RECONCILIATION)?;
            if let Some(size) = size {
                table.insert(
                    key(SCOPED_WITNESS, content).as_slice(),
                    [
                        vec![1],
                        hash.as_bytes().to_vec(),
                        size.to_be_bytes().to_vec(),
                    ]
                    .concat()
                    .as_slice(),
                )?;
                if owned {
                    table.remove(key(SCOPED, content).as_slice())?;
                }
            } else {
                table.remove(key(SCOPED_WITNESS, content).as_slice())?;
            }
        }
        write.commit()?;
        Ok(())
    }
    pub fn pending_scoped_pin_transitions(
        &self,
    ) -> Result<Vec<ContentPinTransition>, ContentPinStoreError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::CONTENT_PIN_RECONCILIATION)?;
        let cursor = table
            .get(SCOPED_CURSOR)?
            .map(|value| value.value().to_vec());
        let mut from = cursor.unwrap_or_else(|| vec![SCOPED]);
        if from.len() > 1 {
            from.push(0);
        }
        let collect = |from: &[u8]| {
            table
                .range(from..&[SCOPED + 1][..])?
                .take(PAGE)
                .map(|row| {
                    let (key, value) = row?;
                    let key = key.value();
                    let value = value.value();
                    if key.len() != 33 || value.len() != 41 || value[0] != 1 {
                        return Err(invalid());
                    }
                    Ok(ContentPinTransition {
                        content_id: ContentId::from_bytes(key[1..].try_into().unwrap()),
                        hash: CiphertextBlobHash::from_bytes(value[9..].try_into().unwrap()),
                        sequence: u64::from_be_bytes(value[1..9].try_into().unwrap()),
                        revision: 0,
                    })
                })
                .collect::<Result<Vec<_>, ContentPinStoreError>>()
        };
        let mut page = collect(&from)?;
        if page.is_empty() {
            page = collect(&[SCOPED])?;
        }
        Ok(page)
    }
    pub fn advance_scoped_pin_transition_cursor(
        &self,
        last: ContentId,
    ) -> Result<(), ContentPinStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        write
            .open_table(schema::CONTENT_PIN_RECONCILIATION)?
            .insert(SCOPED_CURSOR, key(SCOPED, last).as_slice())?;
        write.commit()?;
        Ok(())
    }
    pub fn acknowledge_absent_scoped_pin(
        &self,
        job: &ContentPinTransition,
    ) -> Result<bool, ContentPinStoreError> {
        let content = job.content_id;
        let write = crate::durable_write(&self.store.database())?;
        if scoped_owned(&write, content, job.hash)? {
            return Ok(false);
        }
        {
            let mut table = write.open_table(schema::CONTENT_PIN_RECONCILIATION)?;
            if table
                .get(key(SCOPED, content).as_slice())?
                .is_none_or(|value| value.value() != scoped_value(job))
            {
                return Ok(false);
            }
            table.remove(key(SCOPED, content).as_slice())?;
        }
        write.commit()?;
        Ok(true)
    }
}

impl ContentPinRepository<'_> {
    pub fn finish_scoped_pin_check(
        &self,
        job: &ContentPinTransition,
    ) -> Result<bool, ContentPinStoreError> {
        let content = job.content_id;
        let write = crate::durable_write(&self.store.database())?;
        {
            let mut table = write.open_table(schema::CONTENT_PIN_RECONCILIATION)?;
            if table
                .get(key(SCOPED, content).as_slice())?
                .is_none_or(|value| value.value() != scoped_value(job))
            {
                return Ok(false);
            }
            table.remove(key(SCOPED, content).as_slice())?;
        }
        write.commit()?;
        Ok(true)
    }
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {static INVENTORY_ROWS:std::cell::Cell<usize>=const{std::cell::Cell::new(0)};}
#[cfg(any(test, feature = "test-support"))]
pub fn take_pin_inventory_rows_for_test() -> usize {
    INVENTORY_ROWS.with(|rows| rows.replace(0))
}
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn inventory_row_for_test() {
    INVENTORY_ROWS.with(|rows| rows.set(rows.get() + 1));
}

/// Previously checked metadata for capacity tests. These rows stand in for retained files;
/// tests never serve their synthetic hashes or use this fixture as byte-verification evidence.
#[cfg(any(test, feature = "test-support"))]
pub fn seed_checked_pin_inventory_for_test(
    store: &Store,
    count: u32,
) -> Result<(ContentId, CiphertextBlobHash), ContentPinStoreError> {
    let epoch = {
        let read = store.database().begin_read()?;
        metadata(
            read.open_table(schema::CONTENT_PIN_RECONCILIATION)?
                .get(META)?
                .as_ref()
                .map(|v| v.value()),
        )?
        .1
    };
    let mut first = None;
    for start in (0..count).step_by(512) {
        let write = store.database().begin_write()?;
        let mut pins = write.open_table(schema::CONTENT_PINS)?;
        let mut certificates = write.open_table(schema::CONTENT_PIN_RECONCILIATION)?;
        for n in start..(start + 512).min(count) {
            let mut bytes = [0xe0; 32];
            bytes[..4].copy_from_slice(&n.to_be_bytes());
            let content = ContentId::from_bytes(bytes);
            let hash = CiphertextBlobHash::from_bytes(blake3::derive_key(
                "limits retained file metadata",
                &bytes,
            ));
            first.get_or_insert((content, hash));
            let record = ContentPinRecord {
                revision: 1,
                content_id: content,
                hash,
                ciphertext_bytes: 128,
                references: vec![ContentPinReference {
                    owner_id: super::dm_pin_owner(
                        hub_crypto::LocalMessageDirection::Incoming,
                        content,
                    ),
                    reason: ContentPinReason::ReceivedCopy,
                    created_at_ms: 1,
                    expires_at_ms: None,
                    retain_until_ms: 1,
                }],
                retained_until_ms: 1,
                eligible_after_ms: None,
                last_used_at_ms: 1,
            };
            pins.insert(
                content.as_bytes().as_slice(),
                encode_pin(&record)?.as_slice(),
            )?;
            certificates.insert(
                key(VERIFIED, content).as_slice(),
                [
                    vec![1],
                    epoch.to_be_bytes().to_vec(),
                    hash.as_bytes().to_vec(),
                    128u64.to_be_bytes().to_vec(),
                ]
                .concat()
                .as_slice(),
            )?;
        }
        drop(pins);
        drop(certificates);
        write.commit()?;
    }
    first.ok_or_else(invalid)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_conflicting_tag_cannot_replace_the_current_scoped_owners_repair_hash() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let content = ContentId::from_bytes([91; 32]);
        let hash = CiphertextBlobHash::from_bytes([92; 32]);
        let conflict = CiphertextBlobHash::from_bytes([93; 32]);
        store
            .physical_blobs()
            .add_owner(
                PhysicalBlobKey::from_bytes(*hash.as_bytes()),
                128,
                PhysicalBlobOwner {
                    kind: PhysicalBlobOwnerKind::ScopedAttachment(content),
                },
                1,
            )
            .unwrap();
        let old = store
            .content_pins()
            .pending_scoped_pin_transitions()
            .unwrap()
            .remove(0);
        store
            .content_pins()
            .record_scoped_pin_transition(content, conflict)
            .unwrap();
        assert!(
            !store.content_pins().finish_scoped_pin_check(&old).unwrap(),
            "a delayed check cannot acknowledge a newer transition, even with the same hash"
        );
        assert_eq!(
            store
                .content_pins()
                .pending_scoped_pin_transitions()
                .unwrap()
                .into_iter()
                .map(|job| (job.content_id, job.hash))
                .collect::<Vec<_>>(),
            vec![(content, hash)]
        );
        store
            .content_pins()
            .record_scoped_pin_result(content, hash, Some(128))
            .unwrap();
        assert!(
            store
                .content_pins()
                .pending_scoped_pin_transitions()
                .unwrap()
                .is_empty()
        );
        // A later transient mutation must recover the current target from its checked witness.
        store
            .content_pins()
            .record_scoped_pin_transition(content, conflict)
            .unwrap();
        assert_eq!(
            store
                .content_pins()
                .pending_scoped_pin_transitions()
                .unwrap()
                .into_iter()
                .map(|job| (job.content_id, job.hash))
                .collect::<Vec<_>>(),
            vec![(content, hash)]
        );
    }
}
