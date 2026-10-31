//! A bounded confirmation index evicts old local page caches; frozen locators stay exact.
use super::*;
use hub_core::mailbox::storage_types::client_restore::ClientPublicationReference;

pub(super) fn retain(tx: &redb::WriteTransaction, row: &ClientPublicationRow) -> MailboxResult<()> {
    let head = row.head.decode()?;
    if head.kind != RecordKind::ACCOUNT_AUTHORITY
        || !matches!(
            row.state,
            ClientPublicationState::PUBLISHED | ClientPublicationState::ADOPTED
        )
    {
        return Ok(());
    }
    let owner = row.owner.decode()?;
    let anchor = resolution::publication_job(
        row.account,
        owner.device,
        owner.generation,
        row.store,
        head.kind,
    );
    let prefix = [
        b"publication-confirmed/".as_slice(),
        row.account.as_bytes(),
        &anchor,
    ]
    .concat();
    let end = [prefix.clone(), vec![255; 41]].concat();
    let selected = tx
        .open_table(schema::MAILBOX_RESTORE_JOBS)?
        .range(prefix.as_slice()..end.as_slice())?
        .take(8)
        .map(|item| {
            let (key, value) = item?;
            Ok((
                key.value().to_vec(),
                decode_canonical_body::<ClientPublicationReference>(value.value())?,
            ))
        })
        .collect::<MailboxResult<Vec<_>>>()?;
    if selected
        .iter()
        .any(|(_, reference)| reference.job == row.job)
    {
        return Ok(());
    }
    let previous = selected
        .last()
        .map(|(key, _)| {
            key.get(prefix.len()..prefix.len() + 8)
                .and_then(|bytes| <[u8; 8]>::try_from(bytes).ok())
                .map(u64::from_be_bytes)
                .ok_or(MailboxError::Integrity("confirmation index key"))
        })
        .transpose()?
        .unwrap_or(0);
    let sequence = previous
        .checked_add(1)
        .ok_or(MailboxError::Integrity("confirmation index sequence"))?;
    let key = [
        prefix,
        sequence.to_be_bytes().to_vec(),
        head.record_id.to_vec(),
    ]
    .concat();
    storage::put(
        tx,
        schema::MAILBOX_RESTORE_JOBS,
        &key,
        &encode_canonical_body(&ClientPublicationReference {
            job: row.job,
            ext: Default::default(),
        })?,
    )?;
    if selected.len() == 8
        && let Some((key, oldest)) = selected.first()
    {
        storage::remove(tx, schema::MAILBOX_RESTORE_JOBS, key)?;
        if let Some(old) = load_write(tx, row.account, oldest.job)? {
            let record =
                resolution::reference_key(row.account, anchor, Some(old.head.decode()?.record_id));
            if retention::load_reference(tx, &record)?
                .is_none_or(|reference| reference.ext.pins.unwrap_or(0) == 0)
            {
                storage::remove(tx, schema::MAILBOX_RESTORE_JOBS, &record)?;
            }
        }
        storage::remove(
            tx,
            schema::MAILBOX_RESTORE_JOBS,
            &super::key(row.account, oldest.job),
        )?;
        // Record references and their pin counts survive. Their missing cache falls back to latest.
        retention::queue(tx, row.account, anchor, oldest.job)?;
    }
    Ok(())
}
