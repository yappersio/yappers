//! Durable DM file reclamation. Archive reference counts, pending-delivery edges and dirty
//! hashes move in their source transactions. A cleanup write rechecks only those keyed rows.
use super::*;
use hub_core::ids::{AccountId, DeliveryId};
use hub_crypto::LocalMessageDirection;
use std::collections::BTreeSet;

#[cfg(any(test, feature = "test-support"))]
thread_local! {static CHECKED_FILES:std::cell::Cell<usize>=const{std::cell::Cell::new(0)};}
#[cfg(any(test, feature = "test-support"))]
pub fn take_dm_pin_checks_for_test() -> usize {
    CHECKED_FILES.with(|count| count.replace(0))
}
const DIRTY: u8 = 0;
const PENDING: u8 = 1;
const REVERSE: u8 = 2;
const UNKNOWN: u8 = 3;
const COUNT: u8 = 4;
const ARCHIVE: u8 = 5;
const CURSOR: u8 = 6;
const DELIVERY: u8 = 8;
const READY: &[u8] = &[9];
const REPAIR: u8 = 10;
const DIRTY_CURSOR: u8 = 11;
/// An incoming DM whose archived files went (account, delivery): the received-sticker marks the
/// app keeps for that delivery are swept by id, never by scanning every mark.
const REMOVED_INCOMING: u8 = 12;
const PAGE: usize = 64;

pub fn dm_pin_owner(direction: LocalMessageDirection, content: ContentId) -> ContentPinOwnerId {
    let mut material = [0; 33];
    material[0] = direction_code(direction);
    material[1..].copy_from_slice(content.as_bytes());
    let hash = blake3::derive_key("hub.dm-attachment-pin-owner.v1", &material);
    ContentPinOwnerId::from_bytes(hash[..16].try_into().unwrap())
}
fn direction_code(direction: LocalMessageDirection) -> u8 {
    match direction {
        LocalMessageDirection::Incoming => 1,
        LocalMessageDirection::Outgoing => 2,
    }
}
fn key(tag: u8, fields: &[&[u8]]) -> Vec<u8> {
    let mut key = vec![tag];
    for field in fields {
        key.extend_from_slice(field);
    }
    key
}
type EncodedRows = Vec<(Vec<u8>, Vec<u8>)>;
fn prefix_rows(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    prefix: &[u8],
    after: Option<&[u8]>,
    limit: usize,
) -> Result<EncodedRows, StoreError> {
    let mut start = after.unwrap_or(prefix).to_vec();
    if after.is_some() {
        start.push(0);
    }
    let mut end = prefix.to_vec();
    end.extend([255; 256]);
    table
        .range(start.as_slice()..=end.as_slice())?
        .take(limit)
        .map(|row| {
            row.map(|(k, v)| (k.value().to_vec(), v.value().to_vec()))
                .map_err(StoreError::from)
        })
        .collect()
}
fn bump(
    table: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    key: &[u8],
    add: bool,
) -> Result<(), StoreError> {
    let old = table
        .get(key)?
        .map(|v| v.value().try_into().map(u64::from_be_bytes))
        .transpose()
        .map_err(|_| StoreError::Corrupt("DM file reference count"))?
        .unwrap_or(0);
    let next = if add {
        old.checked_add(1)
    } else {
        old.checked_sub(1)
    }
    .ok_or(StoreError::Corrupt("DM file reference count overflow"))?;
    if next == 0 {
        table.remove(key)?;
    } else {
        table.insert(key, next.to_be_bytes().as_slice())?;
    }
    Ok(())
}
fn count_key(
    account: AccountId,
    hash: CiphertextBlobHash,
    content: ContentId,
    direction: u8,
) -> Vec<u8> {
    key(
        COUNT,
        &[
            account.as_bytes(),
            hash.as_bytes(),
            content.as_bytes(),
            &[direction],
        ],
    )
}
fn dirty(
    table: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    account: AccountId,
    hash: CiphertextBlobHash,
    content: ContentId,
) -> Result<(), StoreError> {
    table.insert(
        key(
            DIRTY,
            &[account.as_bytes(), hash.as_bytes(), content.as_bytes()],
        )
        .as_slice(),
        [].as_slice(),
    )?;
    Ok(())
}
pub(crate) fn initialize(write: &redb::WriteTransaction) -> Result<(), StoreError> {
    write
        .open_table(schema::DM_FILE_REFERENCES)?
        .insert(READY, [1].as_slice())?;
    Ok(())
}
pub(crate) fn archive_ref(
    write: &redb::WriteTransaction,
    account: AccountId,
    delivery: DeliveryId,
    hash: CiphertextBlobHash,
    content: ContentId,
    direction: LocalMessageDirection,
) -> Result<(), StoreError> {
    let mut table = write.open_table(schema::DM_FILE_REFERENCES)?;
    let marker = key(
        ARCHIVE,
        &[account.as_bytes(), delivery.as_bytes(), hash.as_bytes()],
    );
    let value = [content.as_bytes().as_slice(), &[direction_code(direction)]].concat();
    let previous = table.get(marker.as_slice())?.map(|v| v.value().to_vec());
    if previous.as_ref() == Some(&value) {
        return Ok(());
    }
    if let Some(previous) = previous {
        if previous.len() != 33 {
            return Err(StoreError::Corrupt("DM file archive certificate"));
        }
        let old_content = ContentId::from_bytes(previous[..32].try_into().unwrap());
        bump(
            &mut table,
            &count_key(account, hash, old_content, previous[32]),
            false,
        )?;
        dirty(&mut table, account, hash, old_content)?;
    }
    bump(
        &mut table,
        &count_key(account, hash, content, direction_code(direction)),
        true,
    )?;
    table.insert(marker.as_slice(), value.as_slice())?;
    Ok(())
}
pub(crate) fn archive_removed(
    write: &redb::WriteTransaction,
    account: AccountId,
    delivery: DeliveryId,
    hash: CiphertextBlobHash,
    content: ContentId,
    direction: LocalMessageDirection,
) -> Result<(), StoreError> {
    let mut table = write.open_table(schema::DM_FILE_REFERENCES)?;
    let marker = key(
        ARCHIVE,
        &[account.as_bytes(), delivery.as_bytes(), hash.as_bytes()],
    );
    let counted = table.remove(marker.as_slice())?.is_some();
    if counted {
        bump(
            &mut table,
            &count_key(account, hash, content, direction_code(direction)),
            false,
        )?;
    }
    if direction == LocalMessageDirection::Incoming {
        table.insert(
            key(REMOVED_INCOMING, &[account.as_bytes(), delivery.as_bytes()]).as_slice(),
            [].as_slice(),
        )?;
    }
    dirty(&mut table, account, hash, content)
}
pub(crate) fn pending_files(
    write: &redb::WriteTransaction,
    account: AccountId,
    delivery: DeliveryId,
    files: Option<&[(ContentId, CiphertextBlobHash)]>,
) -> Result<(), StoreError> {
    let mut table = write.open_table(schema::DM_FILE_REFERENCES)?;
    let marker = key(DELIVERY, &[account.as_bytes(), delivery.as_bytes()]);
    if table.get(marker.as_slice())?.is_some() {
        return Ok(());
    }
    match files {
        Some(files) => {
            for (content, hash) in files {
                table.insert(
                    key(
                        PENDING,
                        &[
                            account.as_bytes(),
                            hash.as_bytes(),
                            content.as_bytes(),
                            delivery.as_bytes(),
                        ],
                    )
                    .as_slice(),
                    [].as_slice(),
                )?;
                table.insert(
                    key(
                        REVERSE,
                        &[
                            account.as_bytes(),
                            delivery.as_bytes(),
                            hash.as_bytes(),
                            content.as_bytes(),
                        ],
                    )
                    .as_slice(),
                    [].as_slice(),
                )?;
            }
        }
        None => {
            table.insert(
                key(UNKNOWN, &[account.as_bytes(), delivery.as_bytes()]).as_slice(),
                [].as_slice(),
            )?;
        }
    }
    table.insert(marker.as_slice(), [u8::from(files.is_some())].as_slice())?;
    Ok(())
}
pub(crate) fn delivery_settled(
    write: &redb::WriteTransaction,
    account: AccountId,
    delivery: DeliveryId,
) -> Result<(), StoreError> {
    let mut table = write.open_table(schema::DM_FILE_REFERENCES)?;
    let prefix = key(REVERSE, &[account.as_bytes(), delivery.as_bytes()]);
    // D8: a delivery never stops the others, however many edges it left (or however many a
    // crash left unreadable): each page is reclaimed, and one bad edge is dropped alone.
    loop {
        let edges = prefix_rows(&table, &prefix, None, PAGE)?;
        if edges.is_empty() {
            break;
        }
        for (reverse, _) in edges {
            if reverse.len() != 1 + 32 + 16 + 64 {
                table.remove(reverse.as_slice())?;
                continue;
            }
            let hash = CiphertextBlobHash::from_bytes(reverse[49..81].try_into().unwrap());
            let content = ContentId::from_bytes(reverse[81..113].try_into().unwrap());
            table.remove(
                key(
                    PENDING,
                    &[
                        account.as_bytes(),
                        hash.as_bytes(),
                        content.as_bytes(),
                        delivery.as_bytes(),
                    ],
                )
                .as_slice(),
            )?;
            table.remove(reverse.as_slice())?;
            dirty(&mut table, account, hash, content)?;
        }
    }
    table.remove(key(UNKNOWN, &[account.as_bytes(), delivery.as_bytes()]).as_slice())?;
    table.remove(key(DELIVERY, &[account.as_bytes(), delivery.as_bytes()]).as_slice())?;
    Ok(())
}

#[derive(Default, Debug)]
pub struct DmPinCleanupReport {
    pub checked: usize,
    pub removed: usize,
    pub pending: bool,
    pub more: bool,
    pub waiting: BTreeSet<DeliveryId>,
}
impl ContentPinRepository<'_> {
    pub fn dm_cleanup_pending(&self) -> Result<bool, ContentPinStoreError> {
        let read = self.store.database().begin_read()?;
        Ok(!prefix_rows(
            &read.open_table(schema::DM_FILE_REFERENCES)?,
            &[DIRTY],
            None,
            1,
        )?
        .is_empty())
    }
    /// Takes up to `limit` incoming DMs of `account` whose archived files went since the last
    /// take, oldest key first, and answers whether more are left. Nothing is written when none
    /// is waiting.
    pub fn take_removed_incoming_dm_deliveries(
        &self,
        account: AccountId,
        limit: usize,
    ) -> Result<(Vec<DeliveryId>, bool), ContentPinStoreError> {
        let prefix = key(REMOVED_INCOMING, &[account.as_bytes()]);
        {
            let read = self.store.database().begin_read()?;
            let table = read.open_table(schema::DM_FILE_REFERENCES)?;
            if prefix_rows(&table, &prefix, None, 1)?.is_empty() {
                return Ok((Vec::new(), false));
            }
        }
        let write = crate::durable_write(&self.store.database())?;
        let mut deliveries = Vec::new();
        let more;
        {
            let mut table = write.open_table(schema::DM_FILE_REFERENCES)?;
            let rows = prefix_rows(&table, &prefix, None, limit.saturating_add(1))?;
            more = rows.len() > limit;
            for (row, _) in rows.iter().take(limit) {
                table.remove(row.as_slice())?;
                if let Ok(delivery) = <[u8; 16]>::try_from(&row[prefix.len()..]) {
                    deliveries.push(DeliveryId::from_bytes(delivery));
                }
            }
        }
        write.commit()?;
        Ok((deliveries, more))
    }

    /// The process content-admission barrier must be exclusively idle for this write.
    /// No source fingerprint or unrelated pin/outbox row is read.
    pub fn reconcile_dm_cleanup(
        &self,
        account: AccountId,
        now_ms: u64,
    ) -> Result<DmPinCleanupReport, ContentPinStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        let mut report = DmPinCleanupReport::default();
        let mut table = write.open_table(schema::DM_FILE_REFERENCES)?;
        let cursor_key = key(DIRTY_CURSOR, &[account.as_bytes()]);
        let cursor = table
            .get(cursor_key.as_slice())?
            .map(|v| v.value().to_vec());
        let prefix = key(DIRTY, &[account.as_bytes()]);
        let mut jobs = prefix_rows(&table, &prefix, cursor.as_deref(), PAGE + 1)?;
        if jobs.is_empty() && cursor.is_some() {
            jobs = prefix_rows(&table, &prefix, None, PAGE + 1)?;
        }
        if jobs.is_empty() {
            return Ok(report);
        }
        let ready = table.get(READY)?.map(|value| value.value().to_vec());
        if ready.as_deref().is_some_and(|value| value != [1]) {
            return Err(ContentPinStoreError::InvalidRecord);
        }
        if ready.is_none() {
            report.pending = true;
            return Ok(report);
        }
        if write
            .open_table(schema::MESSAGE_ARCHIVE_ATTACHMENTS)?
            .get(&[3][..])?
            .is_some()
        {
            report.pending = true;
            return Ok(report);
        }
        let unknown = prefix_rows(&table, &key(UNKNOWN, &[account.as_bytes()]), None, 1)?;
        for (job, _) in jobs.iter().take(PAGE) {
            if job.len() != 97 {
                return Err(ContentPinStoreError::InvalidRecord);
            }
            report.checked += 1;
            #[cfg(any(test, feature = "test-support"))]
            CHECKED_FILES.with(|count| count.set(count.get() + 1));
            let hash = CiphertextBlobHash::from_bytes(job[33..65].try_into().unwrap());
            let content = ContentId::from_bytes(job[65..97].try_into().unwrap());
            let pending = prefix_rows(
                &table,
                &key(
                    PENDING,
                    &[account.as_bytes(), hash.as_bytes(), content.as_bytes()],
                ),
                None,
                1,
            )?;
            let mut blocked = false;
            if let Some(record) =
                read_pin_in_write(&write, content)?.filter(|record| record.hash == hash)
            {
                for (direction, reason) in [
                    (
                        LocalMessageDirection::Incoming,
                        ContentPinReason::ReceivedCopy,
                    ),
                    (
                        LocalMessageDirection::Outgoing,
                        ContentPinReason::OutgoingTransfer,
                    ),
                ] {
                    if table
                        .get(
                            count_key(account, hash, content, direction_code(direction)).as_slice(),
                        )?
                        .is_some()
                    {
                        continue;
                    }
                    if direction == LocalMessageDirection::Outgoing
                        && (!pending.is_empty() || !unknown.is_empty())
                    {
                        blocked = true;
                        for (edge, _) in pending.iter().chain(unknown.iter()) {
                            if ![49, 113].contains(&edge.len()) {
                                return Err(ContentPinStoreError::InvalidRecord);
                            }
                            report.waiting.insert(DeliveryId::from_bytes(
                                edge[edge.len() - 16..].try_into().unwrap(),
                            ));
                        }
                        continue;
                    }
                    for reference in record.references.iter().filter(|reference| {
                        reference.reason == reason
                            && reference.owner_id == dm_pin_owner(direction, content)
                    }) {
                        remove_reference_in_write(
                            &write,
                            content,
                            reference,
                            now_ms.max(record.last_used_at_ms),
                            self.store.content_lease_now_ms(),
                        )?;
                        report.removed += 1;
                    }
                }
            }
            if !blocked {
                table.remove(job.as_slice())?;
            } else {
                report.pending = true;
            }
        }
        report.more = jobs.len() > PAGE;
        if report.more {
            table.insert(cursor_key.as_slice(), jobs[PAGE - 1].0.as_slice())?;
        } else {
            table.remove(cursor_key.as_slice())?;
        }
        report.pending |= jobs.len() > PAGE;
        drop(table);
        write.commit()?;
        Ok(report)
    }

    pub fn request_dm_pin_repair(&self, account: AccountId) -> Result<(), ContentPinStoreError> {
        let write = crate::durable_write(&self.store.database())?;
        {
            let mut table = write.open_table(schema::DM_FILE_REFERENCES)?;
            let marker = key(REPAIR, &[account.as_bytes()]);
            if table.get(marker.as_slice())?.is_none() {
                table.insert(marker.as_slice(), [].as_slice())?;
            }
        }
        write.commit()?;
        Ok(())
    }

    /// One bounded repair turn, separate from event-driven cleanup. New source writes are
    /// indexed immediately, so insertions behind these cursors cannot escape certification.
    pub fn repair_dm_file_index_page(
        &self,
        account: AccountId,
    ) -> Result<bool, ContentPinStoreError> {
        // B1: once the index is ready and the account has no repair marker, nothing is left to
        // do: answered from a read transaction, without a durable write.
        {
            let read = self.store.database().begin_read()?;
            let table = read.open_table(schema::DM_FILE_REFERENCES)?;
            if table.get(READY)?.is_some()
                && table
                    .get(key(REPAIR, &[account.as_bytes()]).as_slice())?
                    .is_none()
            {
                return Ok(false);
            }
        }
        let write = crate::durable_write(&self.store.database())?;
        let ready = write
            .open_table(schema::DM_FILE_REFERENCES)?
            .get(READY)?
            .is_some();
        if !ready {
            let cursor = write
                .open_table(schema::DM_FILE_REFERENCES)?
                .get(&[CURSOR, 0][..])?
                .map(|v| v.value().to_vec());
            if cursor.as_deref() != Some(&[]) {
                let table = write.open_table(schema::MESSAGE_ARCHIVE_ATTACHMENTS)?;
                let page = prefix_rows(&table, &[1], cursor.as_deref(), PAGE)?;
                for (key, value) in &page {
                    if let Some(row) =
                        crate::message_archive::decode_dm_attachment_audience(key, value)
                            .map_err(|_| ContentPinStoreError::InvalidRecord)?
                    {
                        archive_ref(
                            &write,
                            row.account_id,
                            row.audience.delivery_id,
                            CiphertextBlobHash::from_bytes(key[1..33].try_into().unwrap()),
                            row.audience.content_id,
                            row.audience.direction,
                        )?;
                    }
                }
                write.open_table(schema::DM_FILE_REFERENCES)?.insert(
                    &[CURSOR, 0][..],
                    page.last()
                        .filter(|_| page.len() == PAGE)
                        .map_or(&[][..], |(key, _)| key.as_slice()),
                )?;
                drop(table);
                write.commit()?;
                return Ok(true);
            }
            let cursor = write
                .open_table(schema::DM_FILE_REFERENCES)?
                .get(&[CURSOR, 1][..])?
                .map(|v| v.value().to_vec());
            let next = crate::outbox::repair_dm_file_index_page(&write, cursor.as_deref(), PAGE)?;
            if let Some(next) = next {
                write
                    .open_table(schema::DM_FILE_REFERENCES)?
                    .insert(&[CURSOR, 1][..], next.as_slice())?;
            } else {
                initialize(&write)?;
                write
                    .open_table(schema::DM_FILE_REFERENCES)?
                    .insert(key(REPAIR, &[account.as_bytes()]).as_slice(), [].as_slice())?;
            }
            write.commit()?;
            return Ok(true);
        }
        let marker = key(REPAIR, &[account.as_bytes()]);
        let cursor = write
            .open_table(schema::DM_FILE_REFERENCES)?
            .get(marker.as_slice())?
            .map(|v| v.value().to_vec());
        let Some(cursor) = cursor else {
            return Ok(false);
        };
        let pins = write.open_table(schema::CONTENT_PINS)?;
        let page = prefix_rows(
            &pins,
            &[],
            (!cursor.is_empty()).then_some(cursor.as_slice()),
            PAGE,
        )?;
        let mut table = write.open_table(schema::DM_FILE_REFERENCES)?;
        for (key, value) in &page {
            let content = decode_content_key(key)?;
            let record = decode_pin(content, value)?;
            if record.references.iter().any(|reference| {
                matches!(
                    reference.reason,
                    ContentPinReason::ReceivedCopy | ContentPinReason::OutgoingTransfer
                )
            }) {
                dirty(&mut table, account, record.hash, content)?;
            }
        }
        if page.len() == PAGE {
            table.insert(marker.as_slice(), page.last().unwrap().0.as_slice())?;
        } else {
            table.remove(marker.as_slice())?;
        }
        drop(table);
        drop(pins);
        write.commit()?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::ids::{AccountId, DeliveryId};

    #[test]
    fn a_delivery_with_more_than_a_page_of_edges_settles_them_all() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let account = AccountId::from_bytes([3; 32]);
        let delivery = DeliveryId::from_bytes([4; 16]);
        let files = (0..65_u8)
            .map(|index| {
                (
                    ContentId::from_bytes([index; 32]),
                    CiphertextBlobHash::from_bytes([index.wrapping_add(100); 32]),
                )
            })
            .collect::<Vec<_>>();
        let write = store.database().begin_write().unwrap();
        pending_files(&write, account, delivery, Some(&files)).unwrap();
        delivery_settled(&write, account, delivery).unwrap();
        let table = write.open_table(schema::DM_FILE_REFERENCES).unwrap();
        assert!(
            prefix_rows(
                &table,
                &key(REVERSE, &[account.as_bytes(), delivery.as_bytes()]),
                None,
                1,
            )
            .unwrap()
            .is_empty(),
            "every reverse edge was reclaimed across pages"
        );
        assert!(
            prefix_rows(
                &table,
                &key(DELIVERY, &[account.as_bytes(), delivery.as_bytes()]),
                None,
                1,
            )
            .unwrap()
            .is_empty()
        );
        drop(table);
        write.commit().unwrap();
    }

    #[test]
    fn an_unreadable_pending_edge_is_dropped_alone() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let account = AccountId::from_bytes([5; 32]);
        let delivery = DeliveryId::from_bytes([6; 16]);
        let content = ContentId::from_bytes([7; 32]);
        let hash = CiphertextBlobHash::from_bytes([8; 32]);
        let write = store.database().begin_write().unwrap();
        pending_files(&write, account, delivery, Some(&[(content, hash)])).unwrap();
        {
            let mut table = write.open_table(schema::DM_FILE_REFERENCES).unwrap();
            table
                .insert(
                    key(REVERSE, &[account.as_bytes(), delivery.as_bytes(), &[9; 5]]).as_slice(),
                    [].as_slice(),
                )
                .unwrap();
        }
        delivery_settled(&write, account, delivery).unwrap();
        let table = write.open_table(schema::DM_FILE_REFERENCES).unwrap();
        assert!(
            prefix_rows(
                &table,
                &key(REVERSE, &[account.as_bytes(), delivery.as_bytes()]),
                None,
                4,
            )
            .unwrap()
            .is_empty(),
            "the bad edge is dropped and the good edge reclaimed"
        );
        assert!(
            table
                .get(
                    key(
                        DIRTY,
                        &[account.as_bytes(), hash.as_bytes(), content.as_bytes()]
                    )
                    .as_slice()
                )
                .unwrap()
                .is_some()
        );
        drop(table);
        write.commit().unwrap();
    }

    /// Review M1: an incoming DM's archived files going queues that delivery (and only an
    /// incoming one), taken a page at a time.
    #[test]
    fn a_removed_incoming_dm_is_queued_by_delivery() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let account = AccountId::from_bytes([3; 32]);
        let content = ContentId::from_bytes([7; 32]);
        let hash = CiphertextBlobHash::from_bytes([8; 32]);
        let write = store.database().begin_write().unwrap();
        for (delivery, direction) in [
            (1_u8, LocalMessageDirection::Incoming),
            (2, LocalMessageDirection::Outgoing),
            (3, LocalMessageDirection::Incoming),
        ] {
            let delivery = DeliveryId::from_bytes([delivery; 16]);
            archive_ref(&write, account, delivery, hash, content, direction).unwrap();
            archive_removed(&write, account, delivery, hash, content, direction).unwrap();
        }
        write.commit().unwrap();
        let pins = store.content_pins();
        assert_eq!(
            pins.take_removed_incoming_dm_deliveries(account, 1)
                .unwrap(),
            (vec![DeliveryId::from_bytes([1; 16])], true)
        );
        assert_eq!(
            pins.take_removed_incoming_dm_deliveries(account, 1)
                .unwrap(),
            (vec![DeliveryId::from_bytes([3; 16])], false)
        );
        assert_eq!(
            pins.take_removed_incoming_dm_deliveries(account, 1)
                .unwrap(),
            (Vec::new(), false)
        );
    }

    #[test]
    fn an_unreadable_outbox_edge_does_not_stop_the_repair_page() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let first = [1_u8; 16];
        let second = [2_u8; 16];
        let write = store.database().begin_write().unwrap();
        {
            let mut outbox = write.open_table(schema::OUTBOX).unwrap();
            outbox.insert(first.as_slice(), [0xff].as_slice()).unwrap();
            outbox.insert(second.as_slice(), [0xfe].as_slice()).unwrap();
        }
        let next = crate::outbox::repair_dm_file_index_page(&write, None, 2).unwrap();
        assert_eq!(next.as_deref(), Some(second.as_slice()));
        write.commit().unwrap();
    }
}
