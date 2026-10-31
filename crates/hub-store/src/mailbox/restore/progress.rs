//! Complete encrypted commitments, retained Unknown and bounded explicit cleanup.
use super::*;
fn recovery_progress_key(account: AccountId) -> Vec<u8> {
    [b"recovery-progress/".as_slice(), account.as_bytes()].concat()
}
pub(super) fn advance_recovery(
    tx: &redb::WriteTransaction,
    account: AccountId,
    bytes: usize,
) -> MailboxResult<()> {
    use hub_core::mailbox::storage_types::client_control::ClientControlUsage;
    let key = recovery_progress_key(account);
    let mut progress = tx
        .open_table(schema::MAILBOX_RESTORE_JOBS)?
        .get(key.as_slice())?
        .map(|value| decode_canonical_body::<ClientControlUsage>(value.value()))
        .transpose()?
        .unwrap_or(ClientControlUsage {
            rows: 0,
            bytes: 0,
            ext: Default::default(),
        });
    progress.bytes = progress
        .bytes
        .checked_add(bytes as u64)
        .ok_or(MailboxError::Integrity("recovery progress"))?;
    storage::put(
        tx,
        schema::MAILBOX_RESTORE_JOBS,
        &key,
        &encode_canonical_body(&progress)?,
    )
}
impl MailboxRepository<'_> {
    /// Point-reads durable receive progress for retry accounting, never authority or freshness.
    pub fn recovery_download_progress(&self, account: AccountId) -> MailboxResult<u64> {
        use hub_core::mailbox::storage_types::client_control::ClientControlUsage;
        let read = self.store.database().begin_read()?;
        Ok(read
            .open_table(schema::MAILBOX_RESTORE_JOBS)?
            .get(recovery_progress_key(account).as_slice())?
            .map(|value| {
                decode_canonical_body::<ClientControlUsage>(value.value()).map(|row| row.bytes)
            })
            .transpose()?
            .unwrap_or(0))
    }

    /// Checks all staged encrypted pages outside the writer, then marks completion under CAS.
    pub fn complete_record_download(
        &self,
        account: AccountId,
        job: [u8; 16],
    ) -> MailboxResult<RecoveryProgress> {
        let progress = self
            .record_progress(account, job)?
            .ok_or(MailboxError::NotFound)?;
        let mut row = progress.row;
        if row.state == RecordDownloadState::DISCARDING {
            return Err(MailboxError::StateChanged);
        }
        let head = row.head.decode()?;
        if row.state == RecordDownloadState::UNSUPPORTED
            && row.format_level >= hub_core::FORMAT_LEVEL
        {
            return Err(MailboxError::PendingAuthority);
        }
        if row.next_page != head.page_count || row.received_bytes != u64::from(head.total_bytes) {
            return Err(MailboxError::ImmutableConflict);
        }
        let generation = self.store.database_generation();
        let mut digest = blake3::Hasher::new();
        let mut total = 0_u64;
        for index in 0..head.page_count {
            let page = self.staged_record_page(account, job, index)?;
            let len = u32::try_from(page.len())
                .map_err(|_| MailboxError::Capacity(MailboxPool::Control))?;
            total = total
                .checked_add(u64::from(len))
                .ok_or(MailboxError::Capacity(MailboxPool::Control))?;
            digest.update(&len.to_be_bytes());
            digest.update(&page);
        }
        if total != u64::from(head.total_bytes) || digest.finalize().as_bytes() != &head.digest {
            return Err(MailboxError::ImmutableConflict);
        }
        let database = self.store.database();
        if database.generation() != generation {
            return Err(MailboxError::StateChanged);
        }
        let tx = crate::durable_write(&database)?;
        let old = load_job_write(&tx, account, job)?.ok_or(MailboxError::StateChanged)?;
        if old != row {
            return Err(MailboxError::StateChanged);
        }
        if row.state != RecordDownloadState::INSTALLED {
            row.state = RecordDownloadState::COMPLETE;
        }
        storage::put(
            &tx,
            schema::MAILBOX_RESTORE_JOBS,
            &job_key(account, job),
            &encode_canonical_body(&row)?,
        )?;
        tx.commit()?;
        Ok(RecoveryProgress { row })
    }
    /// Reads exactly one immutable staged encrypted page for a bounded streaming decoder.
    pub fn staged_record_page(
        &self,
        account: AccountId,
        job: [u8; 16],
        index: u32,
    ) -> MailboxResult<Vec<u8>> {
        #[cfg(any(test, feature = "test-support"))]
        if crate::mailbox::test_support::staged_page_failure(account, job, index) {
            return Err(MailboxError::Integrity("injected staged page read failure"));
        }

        let database = self.store.database();
        let read = database.begin_read()?;
        let job_row = read
            .open_table(schema::MAILBOX_RESTORE_JOBS)?
            .get(job_key(account, job).as_slice())?
            .map(|v| decode_canonical_body::<ClientRestoreJob>(v.value()))
            .transpose()?
            .ok_or(MailboxError::NotFound)?;
        check_job(&job_row, account, job)?;
        if index >= job_row.next_page {
            return Err(MailboxError::NotFound);
        }
        let row = read
            .open_table(schema::MAILBOX_RESTORE_PAGES)?
            .get(page_key(account, job, index).as_slice())?
            .map(|v| decode_canonical_body::<ClientRestorePage>(v.value()))
            .transpose()?
            .ok_or(MailboxError::NotFound)?;
        if row.account != account || row.job != job || row.index != index {
            return Err(MailboxError::Integrity("record page identity"));
        }
        Ok(row.bytes.into_inner())
    }
    /// Loads bounded encrypted staging for an offline verification turn; no plaintext rights follow.
    pub fn staged_record_pages(
        &self,
        account: AccountId,
        job: [u8; 16],
    ) -> MailboxResult<(RecoveryProgress, Vec<Vec<u8>>)> {
        let database = self.store.database();
        let read = database.begin_read()?;
        let row = read
            .open_table(schema::MAILBOX_RESTORE_JOBS)?
            .get(job_key(account, job).as_slice())?
            .map(|v| decode_canonical_body::<ClientRestoreJob>(v.value()))
            .transpose()?
            .ok_or(MailboxError::NotFound)?;
        check_job(&row, account, job)?;
        if row.next_page > 1024 {
            return Err(MailboxError::Capacity(MailboxPool::Control));
        }
        let table = read.open_table(schema::MAILBOX_RESTORE_PAGES)?;
        let mut pages = Vec::new();
        let mut total = 0_usize;
        for index in 0..row.next_page {
            let page = table
                .get(page_key(account, job, index).as_slice())?
                .map(|v| decode_canonical_body::<ClientRestorePage>(v.value()))
                .transpose()?
                .ok_or(MailboxError::Integrity("record page missing"))?;
            if page.account != account || page.job != job || page.index != index {
                return Err(MailboxError::Integrity("record page identity"));
            }
            total = total
                .checked_add(page.bytes.len())
                .filter(|n| *n <= 128 * 1024 * 1024)
                .ok_or(MailboxError::Capacity(MailboxPool::Control))?;
            pages.push(page.bytes.into_inner());
        }
        if u64::try_from(total).ok() != Some(row.received_bytes) {
            return Err(MailboxError::Integrity("record staging byte total"));
        }
        Ok((RecoveryProgress { row }, pages))
    }
    /// Retains every encrypted byte when a higher FORMAT_LEVEL is required.
    pub fn retain_record_unknown(&self, account: AccountId, job: [u8; 16]) -> MailboxResult<()> {
        let tx = crate::durable_write(&self.store.database())?;
        let mut row = load_job_write(&tx, account, job)?.ok_or(MailboxError::NotFound)?;
        if row.state == RecordDownloadState::DISCARDING {
            return Err(MailboxError::StateChanged);
        }
        row.state = RecordDownloadState::UNSUPPORTED;
        row.format_level = hub_core::FORMAT_LEVEL;
        storage::put(
            &tx,
            schema::MAILBOX_RESTORE_JOBS,
            &job_key(account, job),
            &encode_canonical_body(&row)?,
        )?;
        tx.commit()?;
        Ok(())
    }
    /// Explicitly removes at most 64 encrypted pages; repeated calls finish the job cleanup.
    pub fn discard_record_turn(&self, account: AccountId, job: [u8; 16]) -> MailboxResult<bool> {
        let tx = crate::durable_write(&self.store.database())?;
        let Some(mut row) = load_job_write(&tx, account, job)? else {
            return Ok(true);
        };
        if row.ext.references.unwrap_or(0) > 0 {
            return Err(MailboxError::PendingAuthority);
        }
        // Invalidate outgoing capability in the first cleanup commit, before any physical page deletion.
        publication::remove(&tx, account, job)?;
        if row.state != RecordDownloadState::DISCARDING {
            row.state = RecordDownloadState::DISCARDING;
            storage::put(
                &tx,
                schema::MAILBOX_RESTORE_JOBS,
                &job_key(account, job),
                &encode_canonical_body(&row)?,
            )?;
        }
        let mut removed = 0;
        let mut more = false;
        for index in 0..row.next_page {
            let key = page_key(account, job, index);
            if tx
                .open_table(schema::MAILBOX_RESTORE_PAGES)?
                .get(key.as_slice())?
                .is_none()
            {
                continue;
            }
            if removed == 64 {
                more = true;
                break;
            }
            storage::remove(&tx, schema::MAILBOX_RESTORE_PAGES, &key)?;
            removed += 1;
        }
        if !more {
            publication::remove(&tx, account, job)?;
            storage::remove(&tx, schema::MAILBOX_RESTORE_JOBS, &job_key(account, job))?;
        }
        tx.commit()?;
        Ok(!more)
    }
}
