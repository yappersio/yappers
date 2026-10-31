//! Indexed release keeps live locator/outbox references without walking publication history.
use super::*;
use hub_core::{
    ids::DeviceId,
    mailbox::{copy::Inner, storage_types::client_restore::ClientPublicationReference},
};

fn queue_prefix(account: AccountId, anchor: [u8; 16]) -> Vec<u8> {
    [
        b"publication-release/".as_slice(),
        account.as_bytes(),
        &anchor,
    ]
    .concat()
}
fn cursor_key(account: AccountId, anchor: [u8; 16]) -> Vec<u8> {
    [
        b"publication-release-cursor/".as_slice(),
        account.as_bytes(),
        &anchor,
    ]
    .concat()
}
pub(super) fn queue(
    tx: &redb::WriteTransaction,
    account: AccountId,
    anchor: [u8; 16],
    job: [u8; 16],
) -> MailboxResult<()> {
    storage::put(
        tx,
        schema::MAILBOX_RESTORE_JOBS,
        &[queue_prefix(account, anchor), job.to_vec()].concat(),
        &encode_canonical_body(&ClientPublicationReference {
            job,
            ext: Default::default(),
        })?,
    )
}
/// Adjusts references held by a locally frozen Inner; absent local records use their existing latest fallback.
pub(crate) fn pin_inner(
    tx: &redb::WriteTransaction,
    account: AccountId,
    inner: &Inner,
    add: bool,
) -> MailboxResult<()> {
    let Some(authority) = &inner.authority else {
        return Ok(());
    };
    let authority = authority.decode()?;
    let certificate = authority.certificate.decode()?;
    let locator = authority.account.decode()?;
    for route in locator.routes.as_slice() {
        let route = route.decode()?;
        let store = route.store.decode()?.store_id;
        let anchor = resolution::publication_job(
            account,
            certificate.device_id,
            certificate.device_generation,
            store,
            RecordKind::ACCOUNT_AUTHORITY,
        );
        let key = resolution::reference_key(account, anchor, Some(route.record_id));
        let reference = load_reference(tx, &key)?;
        let Some(mut reference) = reference else {
            continue;
        };
        let pins = reference.ext.pins.unwrap_or(0);
        let pins = if add {
            pins.checked_add(1)
        } else {
            Some(pins.saturating_sub(1))
        }
        .ok_or(MailboxError::Integrity("publication reference count"))?;
        reference.ext.pins = (pins > 0).then_some(pins);
        if pins == 0 && load_write(tx, account, reference.job)?.is_none() {
            storage::remove(tx, schema::MAILBOX_RESTORE_JOBS, &key)?;
            continue;
        }
        storage::put(
            tx,
            schema::MAILBOX_RESTORE_JOBS,
            &key,
            &encode_canonical_body(&reference)?,
        )?;
    }
    Ok(())
}
pub(super) fn load_reference(
    tx: &redb::WriteTransaction,
    key: &[u8],
) -> MailboxResult<Option<ClientPublicationReference>> {
    tx.open_table(schema::MAILBOX_RESTORE_JOBS)?
        .get(key)?
        .map(|value| decode_canonical_body(value.value()))
        .transpose()
        .map_err(Into::into)
}
type QueuedPublication = (Vec<u8>, Option<ClientPublicationReference>);
fn next_job(key: &[u8], prefix_len: usize) -> Option<[u8; 16]> {
    let suffix = key.get(prefix_len..)?;
    let mut next = [0; 16];
    let len = suffix.len().min(16);
    next.get_mut(..len)?.copy_from_slice(suffix.get(..len)?);
    if suffix.len() < 16 {
        return Some(next);
    }
    for byte in next.iter_mut().rev() {
        if *byte < 255 {
            *byte += 1;
            return Some(next);
        }
        *byte = 0;
    }
    None
}
fn pending(
    tx: &redb::WriteTransaction,
    account: AccountId,
    anchor: [u8; 16],
) -> MailboxResult<(Vec<QueuedPublication>, bool)> {
    let prefix = queue_prefix(account, anchor);
    let cursor = match load_reference(tx, &cursor_key(account, anchor)) {
        Ok(cursor) => cursor,
        Err(MailboxError::Canonical(_) | MailboxError::Unsupported(_)) => None,
        Err(error) => return Err(error),
    };
    let start = cursor.as_ref().map_or_else(
        || prefix.clone(),
        |cursor| [prefix.clone(), cursor.job.to_vec()].concat(),
    );
    let end = [prefix.clone(), vec![255; 17]].concat();
    let selected = tx
        .open_table(schema::MAILBOX_RESTORE_JOBS)?
        .range(start.as_slice()..end.as_slice())?
        .take(16)
        .map(|item| {
            let (key, value) = item?;
            let reference = (key.value().len() == prefix.len() + 16)
                .then(|| decode_canonical_body::<ClientPublicationReference>(value.value()).ok())
                .flatten()
                .filter(|reference| key.value().ends_with(&reference.job));
            Ok((key.value().to_vec(), reference))
        })
        .collect::<MailboxResult<Vec<QueuedPublication>>>()?;
    let next = selected
        .last()
        .and_then(|(key, _)| next_job(key, prefix.len()));
    let exhausted = selected.len() < 16 || next.is_none();
    if exhausted {
        storage::remove(
            tx,
            schema::MAILBOX_RESTORE_JOBS,
            &cursor_key(account, anchor),
        )?;
    } else if let Some(job) = next {
        storage::put(
            tx,
            schema::MAILBOX_RESTORE_JOBS,
            &cursor_key(account, anchor),
            &encode_canonical_body(&ClientPublicationReference {
                job,
                ext: Default::default(),
            })?,
        )?;
    }
    Ok((selected, exhausted))
}
fn own_routes(
    tx: &redb::WriteTransaction,
    account: AccountId,
) -> MailboxResult<Vec<hub_core::mailbox::authority::AuthorityRoute>> {
    let own = tx
        .open_table(schema::MAILBOX_CONTROL)?
        .get(crate::mailbox::control::owner_key(account).as_slice())?
        .map(|value| {
            decode_canonical_body::<
                hub_core::mailbox::storage_types::client_control::ClientControlRow,
            >(value.value())
        })
        .transpose()?;
    own.map(|own| own.own_authority.decode())
        .transpose()?
        .into_iter()
        .flat_map(|locator| locator.routes.into_inner())
        .map(|route| route.decode())
        .collect::<Result<Vec<_>, _>>()
        .map_err(Into::into)
}
fn release_row(
    tx: &redb::WriteTransaction,
    account: AccountId,
    anchor: [u8; 16],
    current: Option<[u8; 16]>,
    own: &[hub_core::mailbox::authority::AuthorityRoute],
    job: [u8; 16],
) -> MailboxResult<bool> {
    let Some(row) = load_write(tx, account, job)? else {
        return Ok(true);
    };
    if current == Some(row.job) {
        return Ok(false);
    }
    row.owner.decode()?;
    let head = row.head.decode()?;
    let record_key = resolution::reference_key(account, anchor, Some(head.record_id));
    let record = load_reference(tx, &record_key)?;
    let canonical = record.as_ref().is_some_and(|record| record.job == row.job);
    if canonical
        && (record
            .as_ref()
            .is_some_and(|record| record.ext.pins.unwrap_or(0) > 0)
            || own.iter().any(|route| {
                route.record_id == head.record_id
                    && route
                        .store
                        .decode()
                        .is_ok_and(|intro| intro.store_id == row.store)
            }))
    {
        return Ok(false);
    }
    storage::remove(
        tx,
        schema::MAILBOX_RESTORE_JOBS,
        &super::key(account, row.job),
    )?;
    if canonical {
        storage::remove(tx, schema::MAILBOX_RESTORE_JOBS, &record_key)?;
    }
    Ok(true)
}
impl MailboxRepository<'_> {
    /// Examines at most 16 indexed releases and frees at most 64 pages from each selected row.
    /// Replaced non-referenced rows are released immediately, stricter than the eight-row archive cap.
    pub fn release_publications(
        &self,
        account: AccountId,
        device: DeviceId,
        generation: u32,
        service: StoreId,
        kind: RecordKind,
    ) -> MailboxResult<bool> {
        let anchor = resolution::publication_job(account, device, generation, service, kind);
        let tx = crate::durable_write(&self.store.database())?;
        let own = own_routes(&tx, account)?;
        let index = resolution::reference_key(account, anchor, None);
        let mut current = load_reference(&tx, &index)?.map(|reference| reference.job);
        if !own.iter().any(|route| {
            route
                .store
                .decode()
                .is_ok_and(|intro| intro.store_id == service)
        }) && let Some(job) = current.take()
        {
            queue(&tx, account, anchor, job)?;
            storage::remove(&tx, schema::MAILBOX_RESTORE_JOBS, &index)?;
        }
        let (selected, mut done) = pending(&tx, account, anchor)?;
        let mut released = Vec::new();
        for (key, reference) in selected {
            let Some(reference) = reference else {
                tracing::warn!("mailbox publication release keeps an unreadable queue row");
                continue;
            };
            match release_row(&tx, account, anchor, current, &own, reference.job) {
                Ok(true) => released.push((key, reference.job)),
                Ok(false) => {}
                Err(MailboxError::Canonical(_) | MailboxError::Unsupported(_)) => {
                    tracing::warn!(
                        "mailbox publication release keeps unsupported retained evidence"
                    );
                }
                Err(error) => return Err(error),
            }
        }
        tx.commit()?;
        for (key, job) in released {
            if self.discard_record_turn(account, job)? {
                let tx = crate::durable_write(&self.store.database())?;
                storage::remove(&tx, schema::MAILBOX_RESTORE_JOBS, &key)?;
                tx.commit()?;
            } else {
                done = false;
            }
        }
        Ok(done)
    }
}
