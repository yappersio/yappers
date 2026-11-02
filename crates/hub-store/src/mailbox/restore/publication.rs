//! Only a fully committed/reopened exact publication can yield an outgoing RecordPut page.
use super::*;
use hub_core::mailbox::{
    requests::RecordPut,
    storage_types::client_restore::{ClientPublicationRow, ClientPublicationState},
};
mod confirmed;
mod discovery;
mod owner;
mod progress;
mod resolution;
pub(crate) mod retention;
mod selection;
#[cfg(test)]
mod tests;
mod usable;
pub use owner::PublicationAuthority;
pub use resolution::publication_job;
/// Frozen already sealed candidate; all pages are bounded individually and by the signed record ceiling.
pub struct PublicationInput<'a> {
    /// Closed current local ownership captured before sealing this candidate.
    pub ownership: &'a PublicationAuthority,
    /// Local publishing account.
    pub account: AccountId,
    /// Originally selected service.
    pub store: StoreId,
    /// Fresh local staging identity.
    pub job: [u8; 16],
    /// Exact signed immutable head.
    pub head: CanonicalBytes<RecordHead, 296>,
    /// Recovery's frozen seed; authority keeps its fresh nonce in each exact encrypted page.
    pub recovery_seed: Option<[u8; 32]>,
    /// Exact ordered encrypted pages; they are never resealed by this repository.
    pub pages: &'a [Vec<u8>],
    /// Frozen requested authority retirement floor.
    pub retire_previous_day: u32,
    /// Corrected preparation time.
    pub now_ms: u64,
}
/// Closed disk-ready capability; cancellation or restart cannot turn incomplete staging into a page.
pub struct DurablePublication {
    row: ClientPublicationRow,
    generation: u64,
}
impl DurablePublication {
    /// Exact immutable signed head retained before the first network attempt.
    pub fn head(&self) -> &CanonicalBytes<RecordHead, 296> {
        &self.row.head
    }
    /// Local publishing account.
    pub const fn account(&self) -> AccountId {
        self.row.account
    }
    /// Originally selected service.
    pub const fn store(&self) -> StoreId {
        self.row.store
    }
    /// Durable local candidate identity.
    pub const fn job(&self) -> [u8; 16] {
        self.row.job
    }
    /// First page without a confirmed response.
    pub const fn next_page(&self) -> u32 {
        self.row.next_page
    }
    /// A bound service reply confirmed activation of the complete exact record.
    pub fn published(&self) -> bool {
        matches!(
            self.row.state,
            ClientPublicationState::PUBLISHED | ClientPublicationState::ADOPTED
        )
    }
}
impl MailboxRepository<'_> {
    /// Stages and checks every byte before atomically committing the candidate, seed and active index.
    /// Incomplete staging grants no publication capability.
    pub fn persist_publication(
        &self,
        input: PublicationInput<'_>,
    ) -> MailboxResult<DurablePublication> {
        self.persist_publication_inner(input, false, None, None, None)
    }
    /// Atomically replaces a resolved candidate while retaining its immutable bytes and horizon.
    pub fn persist_publication_replacement(
        &self,
        input: PublicationInput<'_>,
        previous: &DurablePublication,
    ) -> MailboxResult<DurablePublication> {
        self.persist_publication_inner(input, false, None, Some(previous), None)
    }
    fn persist_publication_inner(
        &self,
        input: PublicationInput<'_>,
        adopted: bool,
        snapshot_revision: Option<u64>,
        predecessor: Option<&DurablePublication>,
        seal_key: Option<[u8; 32]>,
    ) -> MailboxResult<DurablePublication> {
        let head = input.head.decode()?;
        if let Some(previous) = predecessor
            && (previous.account() != input.account
                || previous.store() != input.store
                || previous.job() == input.job
                || previous.generation != input.ownership.generation
                || previous.head().decode()?.kind != head.kind)
        {
            return Err(MailboxError::StateChanged);
        }
        if input.ownership.row.account != input.account
            || input.ownership.row.store != input.store
            || (!adopted && input.ownership.row.slot != head.publisher_slot)
            || input.ownership.kind != head.kind
        {
            return Err(MailboxError::StateChanged);
        }
        if self.store.database_generation() != input.ownership.generation {
            return Err(MailboxError::StateChanged);
        }
        {
            let _guard = self
                .store
                .account_backup_guard
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let read = self.store.database().begin_read()?;
            owner::check_read(
                self.store,
                &read,
                &input.ownership.row,
                input.ownership.kind,
                false,
            )?;
        }
        if usize::try_from(head.page_count).ok() != Some(input.pages.len()) {
            return Err(MailboxError::ImmutableConflict);
        }
        self.begin_record_download(
            input.account,
            input.account,
            input.store,
            input.job,
            input.head.clone(),
            false,
            input.now_ms,
        )?;
        let tx = crate::durable_write(&self.store.database())?;
        let owner = &input.ownership.row;
        retention::queue(
            &tx,
            input.account,
            resolution::publication_job(
                input.account,
                owner.device,
                owner.generation,
                input.store,
                head.kind,
            ),
            input.job,
        )?;
        tx.commit()?;
        let row = ClientPublicationRow {
            account: input.account,
            store: input.store,
            job: input.job,
            head: input.head,
            recovery_seed: input.recovery_seed,
            state: if adopted {
                ClientPublicationState::ADOPTED
            } else {
                ClientPublicationState::READY
            },
            next_page: 0,
            retire_previous_day: input.retire_previous_day,
            owner: CanonicalBytes::from_value(&input.ownership.row)?,
            ext: hub_core::mailbox::storage_types::client_restore::PublicationExtensions {
                snapshot_revision,
                seal_key,
                ..Default::default()
            },
        };
        for (index, page) in input.pages.iter().enumerate() {
            self.stage_record_page(
                row.account,
                row.job,
                u32::try_from(index).map_err(|_| MailboxError::Capacity(MailboxPool::Control))?,
                page,
                input.now_ms,
            )?;
        }
        self.complete_record_download(row.account, row.job)?;
        #[cfg(any(test, feature = "test-support"))]
        if head.kind == RecordKind::ACCOUNT_AUTHORITY
            && crate::mailbox::test_support::publication_failure(row.account)
        {
            return Err(MailboxError::StateChanged);
        }

        let _guard = self
            .store
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let database = self.store.database();
        if database.generation() != input.ownership.generation {
            return Err(MailboxError::StateChanged);
        }
        let tx = crate::durable_write(&database)?;
        owner::check_write(
            self.store,
            &tx,
            &input.ownership.row,
            input.ownership.kind,
            false,
        )?;
        let current = if let Some(old) = load_write(&tx, row.account, row.job)? {
            same(&old, &row)?;
            old
        } else {
            row
        };
        let staged = super::load_job_write(&tx, current.account, current.job)?
            .ok_or(MailboxError::StateChanged)?;
        require_complete(&current, &staged)?;
        storage::put(
            &tx,
            schema::MAILBOX_RESTORE_JOBS,
            &key(current.account, current.job),
            &encode_canonical_body(&current)?,
        )?;
        if let Some(previous) = predecessor {
            let mut row = load_write(&tx, previous.account(), previous.job())?
                .ok_or(MailboxError::StateChanged)?;
            same(&row, &previous.row)?;
            if row.ext.replaced_by.is_some_and(|job| job != current.job) {
                return Err(MailboxError::ImmutableConflict);
            }
            if !matches!(
                row.state,
                ClientPublicationState::DEAD
                    | ClientPublicationState::PUBLISHED
                    | ClientPublicationState::ADOPTED
            ) {
                return Err(MailboxError::StateChanged);
            }
            row.ext.replaced_by = Some(current.job);
            storage::put(
                &tx,
                schema::MAILBOX_RESTORE_JOBS,
                &key(row.account, row.job),
                &encode_canonical_body(&row)?,
            )?;
        }
        resolution::index(&tx, &current, predecessor)?;
        confirmed::retain(&tx, &current)?;
        if adopted {
            super::super::control::revision::bump(&tx, current.account)?;
        }
        tx.commit()?;
        drop(_guard);
        self.durable_publication(current.account, current.job)?
            .ok_or(MailboxError::StateChanged)
    }
    /// Reopens readiness from durable storage, never from caller-provided progress or an in-memory head.
    pub fn durable_publication(
        &self,
        account: AccountId,
        job: [u8; 16],
    ) -> MailboxResult<Option<DurablePublication>> {
        let _guard = self
            .store
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let database = self.store.database();
        let read = database.begin_read()?;
        let row = read
            .open_table(schema::MAILBOX_RESTORE_JOBS)?
            .get(key(account, job).as_slice())?
            .map(|v| decode_canonical_body::<ClientPublicationRow>(v.value()))
            .transpose()?;
        let Some(row) = row else {
            return Ok(None);
        };
        if row.account != account || row.job != job {
            return Err(MailboxError::Integrity("publication identity"));
        }
        if row.state == ClientPublicationState::PREPARING {
            return Ok(None);
        }
        if row.state == ClientPublicationState::UNSUPPORTED {
            return Err(MailboxError::PendingAuthority);
        }
        owner::check_read(
            self.store,
            &read,
            &row.owner.decode()?,
            row.head.decode()?.kind,
            true,
        )?;
        let staged = read
            .open_table(schema::MAILBOX_RESTORE_JOBS)?
            .get(job_key(account, job).as_slice())?
            .map(|v| decode_canonical_body::<ClientRestoreJob>(v.value()))
            .transpose()?
            .ok_or(MailboxError::Integrity("publication staging missing"))?;
        require_complete(&row, &staged)?;
        Ok(Some(DurablePublication {
            row,
            generation: database.generation(),
        }))
    }
}

pub(super) fn key(account: AccountId, job: [u8; 16]) -> Vec<u8> {
    [b"publish/".as_slice(), account.as_bytes(), &job].concat()
}
pub(super) fn remove(
    tx: &redb::WriteTransaction,
    account: AccountId,
    job: [u8; 16],
) -> MailboxResult<()> {
    if load_write(tx, account, job)?.is_some() {
        return Err(MailboxError::PendingAuthority);
    }
    Ok(())
}
fn load_write(
    tx: &redb::WriteTransaction,
    account: AccountId,
    job: [u8; 16],
) -> MailboxResult<Option<ClientPublicationRow>> {
    tx.open_table(schema::MAILBOX_RESTORE_JOBS)?
        .get(key(account, job).as_slice())?
        .map(|v| decode_canonical_body(v.value()))
        .transpose()
        .map_err(Into::into)
}
fn same(old: &ClientPublicationRow, new: &ClientPublicationRow) -> MailboxResult<()> {
    if old.account != new.account
        || old.store != new.store
        || old.job != new.job
        || old.head != new.head
        || old.recovery_seed != new.recovery_seed
        || old.retire_previous_day != new.retire_previous_day
        || old.owner != new.owner
    {
        return Err(MailboxError::ImmutableConflict);
    }
    Ok(())
}
fn require_complete(row: &ClientPublicationRow, staged: &ClientRestoreJob) -> MailboxResult<()> {
    if row.account != staged.account
        || staged.peer != row.account
        || row.store != staged.store
        || row.job != staged.job
        || row.head != staged.head
        || !matches!(
            staged.state,
            RecordDownloadState::COMPLETE | RecordDownloadState::INSTALLED
        )
    {
        return Err(MailboxError::StateChanged);
    }
    Ok(())
}
