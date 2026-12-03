//! Consumer references and one finite orphan sweep share the staging usage cap.
use super::*;
use crate::mailbox::MailboxScanCursor;
use hub_core::mailbox::storage_types::client_restore::ClientPublicationReference;

const UNREFERENCED_MS: u64 = 86_400_000;
const SCOPE: u8 = 50;

pub(in crate::mailbox) fn change_reference(
    tx: &redb::WriteTransaction,
    account: AccountId,
    previous: Option<[u8; 16]>,
    next: Option<[u8; 16]>,
) -> MailboxResult<()> {
    if previous == next {
        return Ok(());
    }
    for (job, add) in [(previous, false), (next, true)] {
        let Some(job) = job else {
            continue;
        };
        let mut row = load_job_write(tx, account, job)?.ok_or(MailboxError::NotFound)?;
        if row.state == RecordDownloadState::DISCARDING {
            return Err(MailboxError::StateChanged);
        }
        let count = row.ext.references.unwrap_or(0);
        let count = if add {
            count.checked_add(1)
        } else {
            count.checked_sub(1)
        }
        .ok_or(MailboxError::Integrity("record consumer reference count"))?;
        row.ext.references = (count > 0).then_some(count);
        if count == 0 {
            row.state = RecordDownloadState::DISCARDING;
        }
        storage::put(
            tx,
            schema::MAILBOX_RESTORE_JOBS,
            &job_key(account, job),
            &encode_canonical_body(&row)?,
        )?;
    }
    Ok(())
}

/// Disposable account-scoped traversal, including a partially discarded job.
#[derive(Clone, Default)]
pub struct RecordCleanupCursor(Option<MailboxScanCursor>);
/// One maintenance turn inspects at most 64 jobs and removes at most 64 pages.
pub struct RecordCleanupPage {
    /// Job rows inspected, including opaque or unusable entries.
    pub scanned: usize,
    /// Unusable rows left without starving later jobs: a row from a newer build, and an
    /// undecodable row still inside its one-day wait before it is deleted.
    pub issues: usize,
    /// The next finite sweep opportunity, or None when this sweep ended.
    pub next: Option<RecordCleanupCursor>,
}
impl MailboxRepository<'_> {
    /// Reclaims consumed jobs immediately and abandoned, unreferenced jobs after one day.
    /// Live publications, parked publisher downloads and pending controls retain their pages.
    pub fn cleanup_record_downloads(
        &self,
        account: AccountId,
        now: u64,
        cursor: RecordCleanupCursor,
    ) -> MailboxResult<RecordCleanupPage> {
        let prefix = [b"job/".as_slice(), account.as_bytes()].concat();
        let maximum = prefix.len() + 16;
        if let Some(after) = &cursor.0 {
            after.validate(&prefix, maximum, SCOPE)?;
        }
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::MAILBOX_RESTORE_JOBS)?;
        let start = cursor
            .0
            .as_ref()
            .map_or(prefix.as_slice(), MailboxScanCursor::key);
        let end = crate::mailbox::inbox_state::storage::prefix_end(&prefix);
        let mut page = RecordCleanupPage {
            scanned: 0,
            issues: 0,
            next: None,
        };
        let mut selected = None;
        let mut undecodable = None;
        for item in table.range(start..end.as_slice())? {
            let (key, value) = item?;
            if cursor
                .0
                .as_ref()
                .is_some_and(|after| !after.includes(key.value()))
            {
                continue;
            }
            if page.scanned == 64 {
                break;
            }
            page.scanned += 1;
            page.next = MailboxScanCursor::after(key.value(), prefix.len(), maximum, SCOPE)
                .map(|after| RecordCleanupCursor(Some(after)));
            let decoded = (key.value().len() == maximum
                && value.value().len() <= ClientRestoreJob::MAX_BODY_BYTES)
                .then(|| decode_canonical_body::<ClientRestoreJob>(value.value()));
            // A row a newer build wrote is well formed for that build: refused, never deleted.
            if let Some(Err(hub_core::codec::CanonicalWireError::Unknown(_))) = &decoded {
                page.issues += 1;
                if page.next.is_none() {
                    break;
                }
                continue;
            }
            let row = decoded.and_then(Result::ok);
            let Some(row) = row
                .filter(|row| row.account == account && job_key(account, row.job) == key.value())
            else {
                // Never-brick R12: a damaged job row still names its job in its key; one day
                // after the sweep first found it, it and its pages are deleted, so it never holds
                // staging space for good. A live publication still naming it keeps it (it is
                // that publication's state).
                if key.value().len() == maximum
                    && let Some(job_bytes) = key.value().get(prefix.len()..)
                    && let Ok(job) = <[u8; 16]>::try_from(job_bytes)
                    && table
                        .get(publication::key(account, job).as_slice())?
                        .is_none()
                {
                    undecodable = Some(job);
                    break;
                }
                page.issues += 1;
                if page.next.is_none() {
                    break;
                }
                continue;
            };
            match eligible(self, &read, &row, now) {
                Ok(true) => {
                    selected = Some(row.job);
                    break;
                }
                Ok(false) => {}
                Err(error @ MailboxError::Store(_)) => return Err(error),
                Err(_) => page.issues += 1,
            }
        }
        if selected.is_none() && undecodable.is_none() && page.scanned < 64 {
            page.next = None;
        }
        drop(table);
        drop(read);
        if let Some(job) = undecodable {
            if !self.discard_undecodable_job(account, job, now)?
                && let Some(RecordCleanupCursor(Some(after))) = &mut page.next
            {
                after.inclusive = true;
            }
            return Ok(page);
        }
        if let Some(job) = selected {
            match self.discard_record_turn(account, job) {
                Ok(false) => {
                    if let Some(RecordCleanupCursor(Some(after))) = &mut page.next {
                        after.inclusive = true;
                    }
                }
                Ok(true) => {}
                Err(MailboxError::PendingAuthority | MailboxError::StateChanged) => {
                    page.issues += 1
                }
                Err(error) => return Err(error),
            }
        }
        Ok(page)
    }
}
impl MailboxRepository<'_> {
    /// A damaged job row: the first sweep that finds it records when (a small `bad/` row); from
    /// one day later each sweep deletes up to 64 of its pages, then the row and the record once
    /// its pages are gone. Answers whether this turn is done with it (`false`: pages remain).
    fn discard_undecodable_job(
        &self,
        account: AccountId,
        job: [u8; 16],
        now: u64,
    ) -> MailboxResult<bool> {
        let tx = crate::durable_write(&self.store.database())?;
        let found_key = [b"bad/".as_slice(), account.as_bytes(), &job].concat();
        let found = tx
            .open_table(schema::MAILBOX_RESTORE_JOBS)?
            .get(found_key.as_slice())?
            .and_then(|value| <[u8; 8]>::try_from(value.value()).ok())
            .map(u64::from_be_bytes);
        let Some(found) = found else {
            storage::put(
                &tx,
                schema::MAILBOX_RESTORE_JOBS,
                &found_key,
                &now.to_be_bytes(),
            )?;
            tx.commit()?;
            return Ok(true);
        };
        if now < found.saturating_add(UNREFERENCED_MS) {
            tx.abort()?;
            return Ok(true);
        }
        let start = page_key(account, job, 0);
        let end = page_key(account, job, u32::MAX);
        let keys = tx
            .open_table(schema::MAILBOX_RESTORE_PAGES)?
            .range(start.as_slice()..=end.as_slice())?
            .take(65)
            .map(|entry| entry.map(|(key, _)| key.value().to_vec()))
            .collect::<Result<Vec<_>, _>>()?;
        let more = keys.len() > 64;
        for key in keys.into_iter().take(64) {
            storage::remove(&tx, schema::MAILBOX_RESTORE_PAGES, &key)?;
        }
        if !more {
            storage::remove(&tx, schema::MAILBOX_RESTORE_JOBS, &job_key(account, job))?;
            storage::remove(&tx, schema::MAILBOX_RESTORE_JOBS, &found_key)?;
        }
        tx.commit()?;
        Ok(!more)
    }
}

fn eligible(
    repo: &MailboxRepository<'_>,
    read: &redb::ReadTransaction,
    row: &ClientRestoreJob,
    now: u64,
) -> MailboxResult<bool> {
    if row.ext.references.unwrap_or(0) > 0 {
        return Ok(false);
    }
    let table = read.open_table(schema::MAILBOX_RESTORE_JOBS)?;
    if table
        .get(publication::key(row.account, row.job).as_slice())?
        .is_some()
    {
        return Ok(false);
    }
    if let Some(value) =
        table.get(super::publisher_download::index_key(row.account, row.store).as_slice())?
    {
        let reference = decode_canonical_body::<ClientPublicationReference>(value.value())?;
        if reference.job == row.job {
            return Ok(false);
        }
    }
    if matches!(
        row.state,
        RecordDownloadState::DISCARDING | RecordDownloadState::INSTALLED
    ) {
        return Ok(true);
    }
    if row.peer == row.account && repo.store.pending_restore_material()?.is_some() {
        return Ok(false);
    }
    Ok(now >= row.updated_at_ms.saturating_add(UNREFERENCED_MS))
}
