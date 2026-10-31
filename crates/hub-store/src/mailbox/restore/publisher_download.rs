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
        if indexed(&tx, account, service)?.is_some_and(|current| current != job) {
            return Ok(false);
        }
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
        let removed = clear(&tx, account, service, previous)?;
        tx.commit()?;
        Ok(removed)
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
        let removed = clear(&tx, account, service, job)?;
        tx.commit()?;
        Ok(removed)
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

fn indexed(
    tx: &redb::WriteTransaction,
    account: AccountId,
    service: StoreId,
) -> MailboxResult<Option<[u8; 16]>> {
    tx.open_table(schema::MAILBOX_RESTORE_JOBS)?
        .get(index_key(account, service).as_slice())?
        .map(|value| {
            decode_canonical_body::<ClientPublicationReference>(value.value())
                .map(|reference| reference.job)
        })
        .transpose()
        .map_err(Into::into)
}
fn clear(
    tx: &redb::WriteTransaction,
    account: AccountId,
    service: StoreId,
    expected: [u8; 16],
) -> MailboxResult<bool> {
    if indexed(tx, account, service)? != Some(expected) {
        return Ok(false);
    }
    storage::remove(
        tx,
        schema::MAILBOX_RESTORE_JOBS,
        &index_key(account, service),
    )?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::indexing_slicing)]
    use super::*;
    #[test]
    fn a_stale_cleanup_cannot_remove_a_replacement_download_index() -> MailboxResult<()> {
        let f = crate::mailbox::test_support::Fixture::new();
        let account = f.local.account();
        let service = crate::mailbox::test_support::Fixture::stores()[0];
        let repo = f.store.mailbox();
        assert!(repo.prepare_publisher_download(account, service, [1; 16])?);
        assert!(repo.prepare_publisher_download(account, service, [2; 16])?);
        let tx = crate::durable_write(&f.store.database())?;
        assert!(!clear(&tx, account, service, [1; 16])?);
        assert_eq!(indexed(&tx, account, service)?, Some([2; 16]));
        tx.commit()?;
        assert!(repo.retire_publisher_download(account, service, None)?);
        Ok(())
    }
}
