//! Restartable bounded record staging keeps unknown ciphertext and exposes no account rights.

use super::{MailboxError, MailboxPool, MailboxRepository, MailboxResult, schema};
use hub_core::{
    bounded::BoundedBytes,
    codec::{CanonicalBody, CanonicalBytes, decode_canonical_body, encode_canonical_body},
    ids::AccountId,
    mailbox::{
        ids::StoreId,
        records::{RecordHead, RecordKind},
        storage_types::client_restore::{ClientRestoreJob, ClientRestorePage, RecordDownloadState},
    },
};
use redb::{ReadableDatabase, ReadableTable};
mod evidence;
mod install;
pub(crate) mod publication;
pub use install::PreparedRecoveryInstall;
pub use publication::{
    DurablePublication, PublicationAuthority, PublicationInput, publication_job,
};
mod progress;
pub(in crate::mailbox) mod retention;
pub use retention::{RecordCleanupCursor, RecordCleanupPage};

/// Pin a complete own recovery stream while the journal needs it. Releasing
/// this pin leaves the record installable until normal cleanup.
pub(crate) fn recovery_reference(
    tx: &redb::WriteTransaction,
    account: AccountId,
    job: [u8; 16],
    acquire: bool,
) -> Result<StoreId, crate::StoreError> {
    let update = || -> MailboxResult<StoreId> {
        let mut row = load_job_write(tx, account, job)?.ok_or(MailboxError::NotFound)?;
        if row.peer != account
            || row.head.decode()?.kind != RecordKind::RECOVERY
            || !matches!(
                row.state,
                RecordDownloadState::COMPLETE | RecordDownloadState::INSTALLED
            )
        {
            return Err(MailboxError::StateChanged);
        }
        let count = row.ext.references.unwrap_or(0);
        let next = if acquire {
            count.checked_add(1)
        } else {
            count.checked_sub(1)
        }
        .ok_or(MailboxError::Integrity("recovery job references"))?;
        row.ext.references = (next != 0).then_some(next);
        storage::put(
            tx,
            schema::MAILBOX_RESTORE_JOBS,
            &job_key(account, job),
            &encode_canonical_body(&row)?,
        )?;
        Ok(row.store)
    };
    update().map_err(|error| match error {
        MailboxError::Store(error) => error,
        _ => crate::StoreError::Corrupt("recovery staging reference"),
    })
}
mod publisher_download;
pub(in crate::mailbox) mod storage;
pub(in crate::mailbox) use evidence::retain_received;
pub use evidence::{RecoveredEvidence, RecoveredEvidencePage};

/// Maximum encrypted pages retained for one local acquisition/publication job.
///
/// bound: live -- pages of restore jobs in flight; undecodable job rows are deleted with their
/// pages (R12).
pub const MAX_STAGED_RECORD_PAGES: u32 = 1024;

/// Exact durable acquisition state; completion means encrypted framing, not trusted account state.
pub struct RecoveryProgress {
    pub(super) row: ClientRestoreJob,
}
impl RecoveryProgress {
    /// Exact candidate metadata for bounded resume requests.
    pub fn row(&self) -> &ClientRestoreJob {
        &self.row
    }
    /// Every declared encrypted page is durably staged and its digest checked.
    pub fn complete(&self) -> bool {
        matches!(
            self.row.state,
            RecordDownloadState::COMPLETE | RecordDownloadState::INSTALLED
        )
    }
}
impl MailboxRepository<'_> {
    /// Starts or resumes the exact same candidate; replacement requires a distinct local job ID.
    #[expect(
        clippy::too_many_arguments,
        reason = "The repository boundary binds account, service, immutable head and local staging identity explicitly."
    )]
    pub fn begin_record_download(
        &self,
        account: AccountId,
        peer: AccountId,
        store: StoreId,
        job: [u8; 16],
        head: CanonicalBytes<RecordHead, 296>,
        latest: bool,
        now_ms: u64,
    ) -> MailboxResult<RecoveryProgress> {
        let decoded = head.decode()?;
        let ceiling = if decoded.kind == RecordKind::ACCOUNT_AUTHORITY {
            65 * 1024 * 1024
        } else if decoded.kind == RecordKind::RECOVERY {
            128 * 1024 * 1024
        } else if decoded.kind == RecordKind::REQUEST_POLICY {
            u32::try_from(hub_core::mailbox::records::RequestPolicy::MAX_BODY_BYTES)
                .map_err(|_| MailboxError::Integrity("request policy maximum"))?
        } else {
            return Err(MailboxError::InvalidInput("staged record kind"));
        };
        if job == [0; 16]
            || decoded.page_count > MAX_STAGED_RECORD_PAGES
            || decoded.total_bytes > ceiling
        {
            return Err(MailboxError::Capacity(MailboxPool::Control));
        }
        let tx = crate::durable_write(&self.store.database())?;
        let key = job_key(account, job);
        if let Some(row) = load_job_write(&tx, account, job)? {
            if row.state == RecordDownloadState::DISCARDING {
                return Err(MailboxError::StateChanged);
            }
            if row.peer != peer || row.store != store || row.head != head || row.latest != latest {
                return Err(MailboxError::ImmutableConflict);
            }
            return Ok(RecoveryProgress { row });
        }
        let row = ClientRestoreJob {
            account,
            peer,
            store,
            job,
            head,
            next_page: 0,
            received_bytes: 0,
            state: RecordDownloadState::DOWNLOADING,
            updated_at_ms: now_ms,
            revision: 1,
            format_level: hub_core::FORMAT_LEVEL,
            latest,
            ext: Default::default(),
        };
        storage::put(
            &tx,
            schema::MAILBOX_RESTORE_JOBS,
            &key,
            &encode_canonical_body(&row)?,
        )?;
        tx.commit()?;
        Ok(RecoveryProgress { row })
    }
    /// Stages one exact page and advances only after the shared durable commit.
    pub fn stage_record_page(
        &self,
        account: AccountId,
        job: [u8; 16],
        index: u32,
        page: &[u8],
        now_ms: u64,
    ) -> MailboxResult<RecoveryProgress> {
        if page.is_empty() || page.len() > 262000 {
            return Err(MailboxError::InvalidInput("record page length"));
        }
        let tx = crate::durable_write(&self.store.database())?;
        let mut row = load_job_write(&tx, account, job)?.ok_or(MailboxError::NotFound)?;
        let key = page_key(account, job, index);
        if let Some(old) = tx
            .open_table(schema::MAILBOX_RESTORE_PAGES)?
            .get(key.as_slice())?
            .map(|v| decode_canonical_body::<ClientRestorePage>(v.value()))
            .transpose()?
        {
            if old.bytes.as_slice() != page {
                return Err(MailboxError::ImmutableConflict);
            }
            return Ok(RecoveryProgress { row });
        }
        if row.state != RecordDownloadState::DOWNLOADING || index != row.next_page {
            return Err(MailboxError::StateChanged);
        }
        let head = row.head.decode()?;
        row.received_bytes = row
            .received_bytes
            .checked_add(
                u64::try_from(page.len())
                    .map_err(|_| MailboxError::Capacity(MailboxPool::Control))?,
            )
            .filter(|n| *n <= u64::from(head.total_bytes))
            .ok_or(MailboxError::InvalidInput("record declared byte total"))?;
        row.next_page = row
            .next_page
            .checked_add(1)
            .filter(|n| *n <= head.page_count)
            .ok_or(MailboxError::InvalidInput("record page count"))?;
        row.revision = row
            .revision
            .checked_add(1)
            .ok_or(MailboxError::Integrity("record revision"))?;
        row.updated_at_ms = now_ms;
        let value = ClientRestorePage {
            account,
            job,
            index,
            bytes: BoundedBytes::new(page.to_vec())
                .map_err(|_| MailboxError::Capacity(MailboxPool::Control))?,
            ext: Default::default(),
        };
        storage::put(
            &tx,
            schema::MAILBOX_RESTORE_PAGES,
            &key,
            &encode_canonical_body(&value)?,
        )?;
        storage::put(
            &tx,
            schema::MAILBOX_RESTORE_JOBS,
            &job_key(account, job),
            &encode_canonical_body(&row)?,
        )?;
        if row.account == row.peer && row.latest && head.kind == RecordKind::RECOVERY {
            progress::advance_recovery(&tx, account, page.len())?;
        }
        tx.commit()?;
        Ok(RecoveryProgress { row })
    }
    /// Reads one current acquisition without mutating its continuation or candidate identity.
    pub fn record_progress(
        &self,
        account: AccountId,
        job: [u8; 16],
    ) -> MailboxResult<Option<RecoveryProgress>> {
        let database = self.store.database();
        let read = database.begin_read()?;
        let row = read
            .open_table(schema::MAILBOX_RESTORE_JOBS)?
            .get(job_key(account, job).as_slice())?
            .map(|v| decode_canonical_body::<ClientRestoreJob>(v.value()))
            .transpose()?;
        row.map(|row| {
            check_job(&row, account, job)?;
            Ok(RecoveryProgress { row })
        })
        .transpose()
    }
}
fn check_job(row: &ClientRestoreJob, account: AccountId, job: [u8; 16]) -> MailboxResult<()> {
    if row.account != account || row.job != job {
        return Err(MailboxError::Integrity("record job identity"));
    }
    Ok(())
}
pub(in crate::mailbox) fn load_job_write(
    tx: &redb::WriteTransaction,
    account: AccountId,
    job: [u8; 16],
) -> MailboxResult<Option<ClientRestoreJob>> {
    let row = tx
        .open_table(schema::MAILBOX_RESTORE_JOBS)?
        .get(job_key(account, job).as_slice())?
        .map(|v| decode_canonical_body::<ClientRestoreJob>(v.value()))
        .transpose()?;
    if let Some(row) = &row {
        check_job(row, account, job)?;
    }
    Ok(row)
}
fn job_key(account: AccountId, job: [u8; 16]) -> Vec<u8> {
    [b"job/".as_slice(), account.as_bytes(), &job].concat()
}
fn page_key(account: AccountId, job: [u8; 16], index: u32) -> Vec<u8> {
    [account.as_bytes().as_slice(), &job, &index.to_be_bytes()].concat()
}
