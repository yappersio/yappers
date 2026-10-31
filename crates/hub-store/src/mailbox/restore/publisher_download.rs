//! One resumable owner download per route; decided staging is released in bounded turns.
use super::*;
use hub_core::mailbox::storage_types::client_restore::ClientPublicationReference;
pub(super) fn index_key(account: AccountId, service: StoreId) -> Vec<u8> {
    [
        b"publisher-download/".as_slice(),
        account.as_bytes(),
        service.as_bytes(),
    ]
    .concat()
}
impl MailboxRepository<'_> {
    /// Reclaims a replaced or digest-failed download before accepting fresh pages.
    pub fn prepare_publisher_download(
        &self,
        account: AccountId,
        service: StoreId,
        job: [u8; 16],
    ) -> MailboxResult<bool> {
        if !self.retire_publisher_download(account, service, Some(job))? {
            return Ok(false);
        }
        let tx = crate::durable_write(&self.store.database())?;
        storage::put(
            &tx,
            schema::MAILBOX_RESTORE_JOBS,
            &index_key(account, service),
            &encode_canonical_body(&ClientPublicationReference {
                job,
                ext: Default::default(),
            })?,
        )?;
        tx.commit()?;
        Ok(true)
    }
    /// Releases a replaced current job, including parked Unknown, in at most 64-page turns.
    pub fn retire_publisher_download(
        &self,
        account: AccountId,
        service: StoreId,
        current: Option<[u8; 16]>,
    ) -> MailboxResult<bool> {
        let Some(previous) = self.publisher_download(account, service)? else {
            return Ok(true);
        };
        let progress = self.record_progress(account, previous)?;
        let discarding = progress
            .as_ref()
            .is_some_and(|progress| progress.row().state == RecordDownloadState::DISCARDING);
        if current == Some(previous) && !discarding {
            return Ok(true);
        }
        if !self.discard_record_turn(account, previous)? {
            return Ok(false);
        }
        let tx = crate::durable_write(&self.store.database())?;
        storage::remove(
            &tx,
            schema::MAILBOX_RESTORE_JOBS,
            &index_key(account, service),
        )?;
        tx.commit()?;
        Ok(true)
    }
    /// Adoption copies pages before this call; Unknown and incomplete downloads remain resumable.
    pub fn release_publisher_download(
        &self,
        account: AccountId,
        service: StoreId,
    ) -> MailboxResult<bool> {
        let Some(job) = self.publisher_download(account, service)? else {
            return Ok(true);
        };
        if let Some(progress) = self.record_progress(account, job)? {
            if matches!(
                progress.row().state,
                RecordDownloadState::DOWNLOADING | RecordDownloadState::UNSUPPORTED
            ) {
                return Ok(false);
            }
            if !self.discard_record_turn(account, job)? {
                return Ok(false);
            }
        }
        let tx = crate::durable_write(&self.store.database())?;
        storage::remove(
            &tx,
            schema::MAILBOX_RESTORE_JOBS,
            &index_key(account, service),
        )?;
        tx.commit()?;
        Ok(true)
    }
    fn publisher_download(
        &self,
        account: AccountId,
        service: StoreId,
    ) -> MailboxResult<Option<[u8; 16]>> {
        let database = self.store.database();
        let read = database.begin_read()?;
        read.open_table(schema::MAILBOX_RESTORE_JOBS)?
            .get(index_key(account, service).as_slice())?
            .map(|value| {
                decode_canonical_body::<ClientPublicationReference>(value.value())
                    .map(|reference| reference.job)
            })
            .transpose()
            .map_err(Into::into)
    }
}
