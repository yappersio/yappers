//! A bounded metadata census detects publication/staging retention leaks in hosted app tests.
use crate::mailbox::{MailboxError, MailboxPool, MailboxResult, schema};
use hub_core::{
    codec::{CanonicalBody, decode_canonical_body},
    ids::{AccountId, DeviceId},
    mailbox::{
        ids::StoreId,
        records::RecordKind,
        storage_types::client_restore::{
            ClientPublicationRow, ClientPublicationState, ClientRestoreJob, RecordDownloadState,
        },
    },
};
use redb::ReadableDatabase;
fn rows<T: CanonicalBody>(
    read: &redb::ReadTransaction,
    account: AccountId,
    prefix: &[u8],
) -> MailboxResult<Vec<T>> {
    let start = [prefix, account.as_bytes()].concat();
    let end = [start.clone(), vec![255; 17]].concat();
    let rows = read
        .open_table(schema::MAILBOX_RESTORE_JOBS)?
        .range(start.as_slice()..end.as_slice())?
        .take(129)
        .map(|item| {
            let (_, value) = item?;
            Ok(decode_canonical_body(value.value())?)
        })
        .collect::<MailboxResult<Vec<T>>>()?;
    if rows.len() > 128 {
        return Err(MailboxError::Capacity(MailboxPool::Control));
    }
    Ok(rows)
}
/// Counts confirmed/live authority rows and non-Unknown owner downloads under one read snapshot.
pub fn publication_census(
    store: &crate::Store,
    account: AccountId,
    device: DeviceId,
    generation: u32,
    service: StoreId,
) -> MailboxResult<(usize, usize, usize)> {
    let database = store.database();
    let read = database.begin_read()?;
    let publications: Vec<ClientPublicationRow> = rows(&read, account, b"publish/")?;
    let publication_jobs = publications
        .iter()
        .map(|row| row.job)
        .collect::<std::collections::BTreeSet<_>>();
    let mut confirmed = 0;
    let mut live = 0;
    for row in publications {
        let owner = row.owner.decode()?;
        if row.store != service
            || owner.device != device
            || owner.generation != generation
            || row.head.decode()?.kind != RecordKind::ACCOUNT_AUTHORITY
        {
            continue;
        }
        match row.state {
            ClientPublicationState::PUBLISHED | ClientPublicationState::ADOPTED => confirmed += 1,
            ClientPublicationState::PREPARING | ClientPublicationState::READY => live += 1,
            _ => return Err(MailboxError::Integrity("unreleased publication state")),
        }
    }
    let downloads: Vec<ClientRestoreJob> = rows(&read, account, b"job/")?;
    let downloads = downloads
        .iter()
        .filter(|row| {
            row.peer == account
                && row.store == service
                && row
                    .head
                    .decode()
                    .is_ok_and(|head| head.kind == RecordKind::ACCOUNT_AUTHORITY)
                && !publication_jobs.contains(&row.job)
                && row.state != RecordDownloadState::UNSUPPORTED
        })
        .count();
    Ok((confirmed, live, downloads))
}

/// Encrypted peer acquisitions still present after production consumer and cleanup turns.
pub fn peer_record_jobs(store: &crate::Store, account: AccountId) -> MailboxResult<Vec<[u8; 16]>> {
    let read = store.database().begin_read()?;
    Ok(rows::<ClientRestoreJob>(&read, account, b"job/")?
        .into_iter()
        .filter(|row| row.peer != account)
        .map(|row| row.job)
        .collect())
}
