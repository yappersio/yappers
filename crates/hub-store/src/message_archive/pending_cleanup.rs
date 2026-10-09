//! Derived, resumable metadata cleanup. Jobs are progress, never authority.
//! Every batch re-reads the live target or validated terminal marker. It never
//! opens ciphertext, adds a product cap, or scans during schema/open.
use super::{
    changes,
    codec::checksum,
    keys::{conversation_key, delivery_index_key},
    model::{MessageArchiveRepository, MessageArchiveStoreError},
    usage::durable_write,
};
use crate::{StoreError, schema};
use hub_core::ids::{AccountId, DeliveryId};
use redb::{ReadableDatabase, ReadableTable};
use std::ops::Bound;

const BATCH: usize = 64;
const MAX_KEY: usize = 1024;
const READY: u8 = 1;
const DEGRADED: u8 = 2;
const JOB_CONTEXT: &str = "hub.message-archive-pending-cleanup-job.v1";
const MANAGER_CONTEXT: &str = "hub.message-archive-pending-cleanup-manager.v1";

#[derive(Clone, Debug, PartialEq, Eq)]
struct Job {
    authority: [u8; 32],
    cursor: Vec<u8>,
}
#[derive(Default)]
struct Manager {
    scan: Vec<u8>,
    done: bool,
    last_target: Option<DeliveryId>,
    discover: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PendingArchiveCleanupProgress {
    pub removed_sources: usize,
    pub scanned_sources: usize,
    pub more: bool,
    pub degraded: bool,
}
struct Authority {
    keep_peer: Option<AccountId>,
    fingerprint: [u8; 32],
}
fn job_key(tag: u8, account: AccountId, target: DeliveryId) -> Vec<u8> {
    [
        vec![tag],
        account.as_bytes().to_vec(),
        target.as_bytes().to_vec(),
    ]
    .concat()
}
fn manager_key(account: AccountId) -> Vec<u8> {
    [vec![0], account.as_bytes().to_vec()].concat()
}
fn checked<'a>(
    context: &str,
    bytes: &'a [u8],
    maximum: usize,
) -> Result<&'a [u8], MessageArchiveStoreError> {
    if bytes.len() < 33 || bytes.len() > maximum {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    let end = bytes.len() - 32;
    if checksum(context, &bytes[..end]).as_bytes() != &bytes[end..] {
        return Err(MessageArchiveStoreError::InvalidRecord);
    }
    Ok(&bytes[..end])
}
fn finish(context: &str, mut bytes: Vec<u8>) -> Vec<u8> {
    let digest = checksum(context, &bytes);
    bytes.extend_from_slice(digest.as_bytes());
    bytes
}
impl Job {
    fn encode(&self) -> Vec<u8> {
        let mut bytes = vec![1];
        bytes.extend_from_slice(&self.authority);
        bytes.extend_from_slice(&(self.cursor.len() as u16).to_be_bytes());
        bytes.extend_from_slice(&self.cursor);
        finish(JOB_CONTEXT, bytes)
    }
    fn decode(bytes: &[u8], prefix: &[u8]) -> Result<Self, MessageArchiveStoreError> {
        let body = checked(JOB_CONTEXT, bytes, 1 + 32 + 2 + MAX_KEY + 32)?;
        if body.len() < 35 || body[0] != 1 {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        let length = u16::from_be_bytes(
            body[33..35]
                .try_into()
                .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
        ) as usize;
        if length > MAX_KEY
            || body.len() != 35 + length
            || (length != 0 && !body[35..].starts_with(prefix))
        {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        Ok(Self {
            authority: body[1..33]
                .try_into()
                .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
            cursor: body[35..].to_vec(),
        })
    }
}
impl Manager {
    fn encode(&self) -> Vec<u8> {
        let mut bytes = vec![1, u8::from(self.done), u8::from(self.discover)];
        bytes.extend_from_slice(&(self.scan.len() as u16).to_be_bytes());
        bytes.extend_from_slice(&self.scan);
        bytes.push(u8::from(self.last_target.is_some()));
        if let Some(target) = self.last_target {
            bytes.extend_from_slice(target.as_bytes());
        }
        finish(MANAGER_CONTEXT, bytes)
    }
    fn decode(bytes: &[u8], prefix: &[u8]) -> Result<Self, MessageArchiveStoreError> {
        let body = checked(MANAGER_CONTEXT, bytes, 5 + MAX_KEY + 1 + 16 + 32)?;
        if body.len() < 6 || body[0] != 1 || body[1] > 1 || body[2] > 1 {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        let length = u16::from_be_bytes(
            body[3..5]
                .try_into()
                .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
        ) as usize;
        if length > MAX_KEY
            || body.len() < 6 + length
            || (length != 0 && !body[5..5 + length].starts_with(prefix))
        {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        let last_target = match (body[5 + length], body.len() - 6 - length) {
            (0, 0) => None,
            (1, 16) => Some(DeliveryId::from_bytes(
                body[6 + length..]
                    .try_into()
                    .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
            )),
            _ => return Err(MessageArchiveStoreError::InvalidRecord),
        };
        Ok(Self {
            done: body[1] == 1,
            discover: body[2] == 1,
            scan: body[5..5 + length].to_vec(),
            last_target,
        })
    }
}
fn authority(
    write: &redb::WriteTransaction,
    account: AccountId,
    target: DeliveryId,
) -> Result<Option<Authority>, MessageArchiveStoreError> {
    let key = delivery_index_key(account, target);
    let native = write
        .open_table(schema::MESSAGE_ARCHIVE_TOMBSTONES)
        .map_err(StoreError::from)?;
    if let Some(value) = native.get(key.as_slice()).map_err(StoreError::from)? {
        let proof = changes::decode_tombstone(value.value())?;
        if proof.peer_account_id == account
            || proof.peer_account_id.as_bytes() == &[0; 32]
            || (proof.author_account_id != account
                && proof.author_account_id != proof.peer_account_id)
        {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        let mut hash = blake3::Hasher::new_derive_key("hub.pending-cleanup-progress-authority.v1");
        hash.update(&[1]);
        hash.update(value.value());
        return Ok(Some(Authority {
            keep_peer: None,
            fingerprint: *hash.finalize().as_bytes(),
        }));
    }
    let copied = write
        .open_table(schema::MESSAGE_ARCHIVE_COPIED_TOMBSTONES)
        .map_err(StoreError::from)?;
    if let Some(value) = copied.get(key.as_slice()).map_err(StoreError::from)? {
        let proof = super::sibling_changes::decode_copied_tombstone(value.value())?;
        if proof.peer_account_id == account || proof.peer_account_id.as_bytes() == &[0; 32] {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        let mut hash = blake3::Hasher::new_derive_key("hub.pending-cleanup-progress-authority.v1");
        hash.update(&[2]);
        hash.update(value.value());
        return Ok(Some(Authority {
            keep_peer: None,
            fingerprint: *hash.finalize().as_bytes(),
        }));
    }
    let Some((message, _)) = changes::record_in_write(write, account, target)? else {
        return Ok(None);
    };
    let mut hash = blake3::Hasher::new_derive_key("hub.pending-cleanup-progress-authority.v1");
    hash.update(&[3]);
    hash.update(&conversation_key(account, message.peer_account_id));
    hash.update(target.as_bytes());
    Ok(Some(Authority {
        keep_peer: Some(message.peer_account_id),
        fingerprint: *hash.finalize().as_bytes(),
    }))
}

/// Called only after the target or terminal marker exists in the same writer.
pub(super) fn enqueue_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    target: DeliveryId,
) -> Result<(), MessageArchiveStoreError> {
    let Some(current) = authority(write, account, target)? else {
        return Ok(());
    };
    let prefix = changes::pending_target_prefix(account, target);
    let pending = write
        .open_table(schema::MESSAGE_ARCHIVE_PENDING)
        .map_err(StoreError::from)?;
    let present = pending
        .range(prefix.as_slice()..)
        .map_err(StoreError::from)?
        .next()
        .transpose()
        .map_err(StoreError::from)?
        .is_some_and(|(key, _)| key.value().starts_with(&prefix));
    drop(pending);
    let key = job_key(READY, account, target);
    let mut jobs = write
        .open_table(schema::MESSAGE_ARCHIVE_PENDING_CLEANUP)
        .map_err(StoreError::from)?;
    if !present {
        jobs.remove(key.as_slice()).map_err(StoreError::from)?;
        jobs.remove(job_key(DEGRADED, account, target).as_slice())
            .map_err(StoreError::from)?;
        return Ok(());
    }
    let keep = jobs
        .get(key.as_slice())
        .map_err(StoreError::from)?
        .and_then(|value| Job::decode(value.value(), &prefix).ok())
        .is_some_and(|job| job.authority == current.fingerprint);
    if !keep {
        jobs.insert(
            key.as_slice(),
            Job {
                authority: current.fingerprint,
                cursor: Vec::new(),
            }
            .encode()
            .as_slice(),
        )
        .map_err(StoreError::from)?;
        jobs.remove(job_key(DEGRADED, account, target).as_slice())
            .map_err(StoreError::from)?;
    }
    Ok(())
}
fn next_job(
    write: &redb::WriteTransaction,
    account: AccountId,
    after: Option<DeliveryId>,
) -> Result<Option<DeliveryId>, MessageArchiveStoreError> {
    let prefix = [vec![READY], account.as_bytes().to_vec()].concat();
    let table = write
        .open_table(schema::MESSAGE_ARCHIVE_PENDING_CLEANUP)
        .map_err(StoreError::from)?;
    for round in 0..2 {
        let cursor = after.map(|target| job_key(READY, account, target));
        let lower = if round == 0 {
            cursor
                .as_deref()
                .map_or(Bound::Included(prefix.as_slice()), Bound::Excluded)
        } else {
            Bound::Included(prefix.as_slice())
        };
        if let Some(item) = table
            .range::<&[u8]>((lower, Bound::Unbounded))
            .map_err(StoreError::from)?
            .next()
        {
            let (key, _) = item.map_err(StoreError::from)?;
            if key.value().starts_with(&prefix) {
                if key.value().len() != 49 {
                    return Err(MessageArchiveStoreError::InvalidRecord);
                }
                return Ok(Some(DeliveryId::from_bytes(
                    key.value()[33..]
                        .try_into()
                        .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
                )));
            }
        }
    }
    Ok(None)
}
fn discover(
    write: &redb::WriteTransaction,
    account: AccountId,
    manager: &mut Manager,
) -> Result<usize, MessageArchiveStoreError> {
    let prefix = [vec![1], account.as_bytes().to_vec()].concat();
    let table = write
        .open_table(schema::MESSAGE_ARCHIVE_PENDING)
        .map_err(StoreError::from)?;
    let lower = if manager.scan.is_empty() {
        Bound::Included(prefix.as_slice())
    } else {
        Bound::Excluded(manager.scan.as_slice())
    };
    let mut keys = Vec::new();
    let mut more = false;
    for item in table
        .range::<&[u8]>((lower, Bound::Unbounded))
        .map_err(StoreError::from)?
    {
        let (key, _) = item.map_err(StoreError::from)?;
        if !key.value().starts_with(&prefix) {
            break;
        }
        if keys.len() == BATCH {
            more = true;
            break;
        }
        if key.value().len() > MAX_KEY {
            return Err(MessageArchiveStoreError::InvalidRecord);
        }
        keys.push(key.value().to_vec());
    }
    drop(table);
    for key in &keys {
        if key.len() >= changes::PENDING_TARGET_PREFIX_BYTES {
            let target = DeliveryId::from_bytes(
                key[33..49]
                    .try_into()
                    .map_err(|_| MessageArchiveStoreError::InvalidRecord)?,
            );
            let exists = write
                .open_table(schema::MESSAGE_ARCHIVE_PENDING_CLEANUP)
                .map_err(StoreError::from)?
                .get(job_key(READY, account, target).as_slice())
                .map_err(StoreError::from)?
                .is_some();
            let degraded = write
                .open_table(schema::MESSAGE_ARCHIVE_PENDING_CLEANUP)
                .map_err(StoreError::from)?
                .get(job_key(DEGRADED, account, target).as_slice())
                .map_err(StoreError::from)?
                .is_some();
            if !exists && !degraded {
                enqueue_in_write(write, account, target)?;
            }
        }
    }
    if let Some(last) = keys.last() {
        manager.scan = last.clone();
    }
    manager.done = !more;
    Ok(keys.len())
}
fn sweep(
    write: &redb::WriteTransaction,
    account: AccountId,
    target: DeliveryId,
) -> Result<(usize, bool), MessageArchiveStoreError> {
    let key = job_key(READY, account, target);
    let prefix = changes::pending_target_prefix(account, target);
    let stored = write
        .open_table(schema::MESSAGE_ARCHIVE_PENDING_CLEANUP)
        .map_err(StoreError::from)?
        .get(key.as_slice())
        .map_err(StoreError::from)?
        .map(|value| Job::decode(value.value(), &prefix))
        .ok_or(MessageArchiveStoreError::PreparedStateChanged)?;
    let current = match authority(write, account, target) {
        Ok(Some(current)) => current,
        Ok(None) => {
            write
                .open_table(schema::MESSAGE_ARCHIVE_PENDING_CLEANUP)
                .map_err(StoreError::from)?
                .remove(key.as_slice())
                .map_err(StoreError::from)?;
            return Ok((0, false));
        }
        Err(MessageArchiveStoreError::InvalidRecord | MessageArchiveStoreError::Corrupt(_)) => {
            let diagnostic = stored.unwrap_or_else(|_| Job {
                authority: [0; 32],
                cursor: Vec::new(),
            });
            let mut jobs = write
                .open_table(schema::MESSAGE_ARCHIVE_PENDING_CLEANUP)
                .map_err(StoreError::from)?;
            jobs.insert(
                job_key(DEGRADED, account, target).as_slice(),
                diagnostic.encode().as_slice(),
            )
            .map_err(StoreError::from)?;
            jobs.remove(key.as_slice()).map_err(StoreError::from)?;
            return Ok((0, true));
        }
        Err(error) => return Err(error),
    };
    // Derived cursor corruption can restart work, but cannot grant authority
    // or remove an original without the fresh proof and full paired-row checks.
    let mut job = stored.unwrap_or_else(|_| Job {
        authority: current.fingerprint,
        cursor: Vec::new(),
    });
    if job.authority != current.fingerprint {
        job.authority = current.fingerprint;
        job.cursor.clear();
    }
    let table = write
        .open_table(schema::MESSAGE_ARCHIVE_PENDING)
        .map_err(StoreError::from)?;
    let lower = if job.cursor.is_empty() {
        Bound::Included(prefix.as_slice())
    } else {
        Bound::Excluded(job.cursor.as_slice())
    };
    let mut rows = Vec::new();
    let mut more = false;
    let mut degraded = false;
    for item in table
        .range::<&[u8]>((lower, Bound::Unbounded))
        .map_err(StoreError::from)?
    {
        let (source, value) = item.map_err(StoreError::from)?;
        if !source.value().starts_with(&prefix) {
            break;
        }
        if rows.len() == BATCH {
            more = true;
            break;
        }
        if source.value().len() > MAX_KEY
            || value.value().len() > changes::pending_recovery_value_bound()
        {
            degraded = true;
            break;
        }
        rows.push((source.value().to_vec(), value.value().to_vec()));
    }
    drop(table);
    let mut removed = 0;
    for (source, value) in &rows {
        match changes::cleanup_pending_pair_in_write(
            write,
            account,
            target,
            source,
            value,
            current.keep_peer,
        ) {
            Ok(changed) => {
                removed += usize::from(changed);
                job.cursor = source.clone();
            }
            Err(MessageArchiveStoreError::InvalidRecord) => {
                degraded = true;
                break;
            }
            Err(error) => return Err(error),
        }
    }
    let mut jobs = write
        .open_table(schema::MESSAGE_ARCHIVE_PENDING_CLEANUP)
        .map_err(StoreError::from)?;
    if degraded {
        jobs.insert(
            job_key(DEGRADED, account, target).as_slice(),
            job.encode().as_slice(),
        )
        .map_err(StoreError::from)?;
        jobs.remove(key.as_slice()).map_err(StoreError::from)?;
    } else if more {
        jobs.insert(key.as_slice(), job.encode().as_slice())
            .map_err(StoreError::from)?;
    } else {
        jobs.remove(key.as_slice()).map_err(StoreError::from)?;
    }
    Ok((removed, degraded))
}
/// Whether `account` has nothing to clean: its last discovery pass finished
/// and no target job waits. A manager that does not decode is not idle, so
/// the writer reports it.
fn idle(
    read: &redb::ReadTransaction,
    account: AccountId,
) -> Result<bool, MessageArchiveStoreError> {
    let prefix = [vec![1], account.as_bytes().to_vec()].concat();
    let table = read
        .open_table(schema::MESSAGE_ARCHIVE_PENDING_CLEANUP)
        .map_err(StoreError::from)?;
    let done = table
        .get(manager_key(account).as_slice())
        .map_err(StoreError::from)?
        .is_some_and(|value| {
            Manager::decode(value.value(), &prefix).is_ok_and(|manager| manager.done)
        });
    if !done {
        return Ok(false);
    }
    let ready = [vec![READY], account.as_bytes().to_vec()].concat();
    let waiting = table
        .range::<&[u8]>(ready.as_slice()..)
        .map_err(StoreError::from)?
        .next()
        .transpose()
        .map_err(StoreError::from)?
        .is_some_and(|(key, _)| key.value().starts_with(&ready));
    Ok(!waiting)
}
impl MessageArchiveRepository<'_> {
    /// One event asks for a new discovery pass only after the last completed;
    /// unfinished cursors/jobs are never reset by unrelated notifications.
    pub fn request_pending_cleanup(
        &self,
        account: AccountId,
    ) -> Result<(), MessageArchiveStoreError> {
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable_write(&mut write)?;
        let prefix = [vec![1], account.as_bytes().to_vec()].concat();
        let key = manager_key(account);
        let mut table = write
            .open_table(schema::MESSAGE_ARCHIVE_PENDING_CLEANUP)
            .map_err(StoreError::from)?;
        let mut manager = table
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| Manager::decode(value.value(), &prefix))
            .transpose()?
            .unwrap_or_default();
        if manager.done {
            manager.scan.clear();
            manager.done = false;
        }
        table
            .insert(key.as_slice(), manager.encode().as_slice())
            .map_err(StoreError::from)?;
        drop(table);
        write.commit().map_err(StoreError::from)?;
        Ok(())
    }
    /// Exactly one discovery page or target page (<=64 sources), then releases
    /// the writer. The owner yields before advancing again. With nothing to
    /// do it only reads, so an idle owner woken by every message costs no
    /// durable write.
    pub fn progress_pending_cleanup(
        &self,
        account: AccountId,
    ) -> Result<PendingArchiveCleanupProgress, MessageArchiveStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        if idle(&read, account)? {
            return Ok(PendingArchiveCleanupProgress {
                removed_sources: 0,
                scanned_sources: 0,
                more: false,
                degraded: false,
            });
        }
        drop(read);
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable_write(&mut write)?;
        let prefix = [vec![1], account.as_bytes().to_vec()].concat();
        let key = manager_key(account);
        let mut manager = write
            .open_table(schema::MESSAGE_ARCHIVE_PENDING_CLEANUP)
            .map_err(StoreError::from)?
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| Manager::decode(value.value(), &prefix))
            .transpose()?
            .unwrap_or_default();
        let next = next_job(&write, account, manager.last_target)?;
        let mut scanned_sources = 0;
        let (removed_sources, degraded) = if !manager.done && (manager.discover || next.is_none()) {
            scanned_sources = discover(&write, account, &mut manager)?;
            manager.discover = false;
            (0, false)
        } else if let Some(target) = next {
            manager.last_target = Some(target);
            manager.discover = true;
            sweep(&write, account, target)?
        } else {
            (0, false)
        };
        let more = !manager.done || next_job(&write, account, manager.last_target)?.is_some();
        write
            .open_table(schema::MESSAGE_ARCHIVE_PENDING_CLEANUP)
            .map_err(StoreError::from)?
            .insert(key.as_slice(), manager.encode().as_slice())
            .map_err(StoreError::from)?;
        write.commit().map_err(StoreError::from)?;
        Ok(PendingArchiveCleanupProgress {
            removed_sources,
            scanned_sources,
            more,
            degraded,
        })
    }
}

#[cfg(test)]
mod idle_tests {
    use crate::Store;
    use hub_core::ids::AccountId;
    use std::time::Duration;

    #[test]
    fn an_idle_progress_only_reads_and_never_waits_for_the_writer() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let account = AccountId::from_bytes([1; 32]);
        store
            .message_archive()
            .request_pending_cleanup(account)
            .unwrap();
        while store
            .message_archive()
            .progress_pending_cleanup(account)
            .unwrap()
            .more
        {}
        // Another writer holds the database: a progress that opened a write
        // would wait for it.
        let writer = store.database().begin_write().unwrap();
        let (sent, received) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let _ = sent.send(store.message_archive().progress_pending_cleanup(account));
            });
            let progress = received.recv_timeout(Duration::from_secs(60));
            drop(writer);
            let progress = progress
                .expect("an idle progress returns without the writer")
                .unwrap();
            assert!(!progress.more);
            assert_eq!((progress.removed_sources, progress.scanned_sources), (0, 0));
        });
    }
}
