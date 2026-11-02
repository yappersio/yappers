//! Exact page retries and bound publication progress.
use super::*;
impl MailboxRepository<'_> {
    /// Reads one exact bounded committed page, checking its immutable publication identity again.
    pub fn publication_page(
        &self,
        publication: &DurablePublication,
        index: u32,
    ) -> MailboxResult<RecordPut> {
        let current = self
            .durable_publication(publication.row.account, publication.row.job)?
            .ok_or(MailboxError::StateChanged)?;
        same(&current.row, &publication.row)?;
        if current.generation != publication.generation
            || index >= current.row.head.decode()?.page_count
        {
            return Err(MailboxError::StateChanged);
        }
        let page = self.staged_record_page(current.row.account, current.row.job, index)?;
        let _guard = self
            .store
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let read = self.store.database().begin_read()?;
        owner::check_read(
            self.store,
            &read,
            &current.row.owner.decode()?,
            current.row.head.decode()?.kind,
            true,
        )?;
        let live = read
            .open_table(schema::MAILBOX_RESTORE_JOBS)?
            .get(key(current.row.account, current.row.job).as_slice())?
            .map(|v| decode_canonical_body::<ClientPublicationRow>(v.value()))
            .transpose()?
            .ok_or(MailboxError::StateChanged)?;
        same(&live, &current.row)?;
        if !matches!(
            live.state,
            ClientPublicationState::READY | ClientPublicationState::PUBLISHED
        ) {
            return Err(MailboxError::StateChanged);
        }
        if self.store.database_generation() != publication.generation {
            return Err(MailboxError::StateChanged);
        }
        Ok(RecordPut {
            head: current.row.head,
            page_index: index,
            page: BoundedBytes::new(page)
                .map_err(|_| MailboxError::Capacity(MailboxPool::Control))?,
            retire_previous_day: current.row.retire_previous_day,
            ext: Default::default(),
        })
    }
    /// Persists only a bound response for an exact submitted page; lost responses leave identical retries available.
    pub fn record_publication_result(
        &self,
        publication: &DurablePublication,
        index: u32,
        complete: bool,
    ) -> MailboxResult<()> {
        let _guard = self
            .store
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let database = self.store.database();
        if database.generation() != publication.generation {
            return Err(MailboxError::StateChanged);
        }
        let tx = crate::durable_write(&database)?;
        owner::check_write(
            self.store,
            &tx,
            &publication.row.owner.decode()?,
            publication.row.head.decode()?.kind,
            true,
        )?;
        let mut row = load_write(&tx, publication.row.account, publication.row.job)?
            .ok_or(MailboxError::StateChanged)?;
        same(&row, &publication.row)?;
        if row.state == ClientPublicationState::PUBLISHED {
            return Ok(());
        }
        if !matches!(
            row.state,
            ClientPublicationState::READY | ClientPublicationState::PUBLISHED
        ) || index >= row.head.decode()?.page_count
        {
            return Err(MailboxError::StateChanged);
        }
        if index > row.next_page {
            return Err(MailboxError::StateChanged);
        }
        if index == row.next_page {
            row.next_page = index.saturating_add(1);
        }
        if !complete && row.next_page == row.head.decode()?.page_count {
            row.next_page = 0;
        }
        if complete {
            row.state = ClientPublicationState::PUBLISHED;
        }
        storage::put(
            &tx,
            schema::MAILBOX_RESTORE_JOBS,
            &key(row.account, row.job),
            &encode_canonical_body(&row)?,
        )?;
        confirmed::retain(&tx, &row)?;
        if complete
            && matches!(
                row.head.decode()?.kind,
                RecordKind::ACCOUNT_AUTHORITY | RecordKind::REQUEST_POLICY
            )
        {
            super::super::super::control::revision::bump(&tx, row.account)?;
        }
        tx.commit()?;
        Ok(())
    }
}
