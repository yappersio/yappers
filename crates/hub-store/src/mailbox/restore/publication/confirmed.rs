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
    // The store CAS counter orders this disposable cache only; it grants no authority.
    let key = [
        prefix.clone(),
        head.revision.to_be_bytes().to_vec(),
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
    let end = [prefix.clone(), vec![255; 41]].concat();
    let selected = tx
        .open_table(schema::MAILBOX_RESTORE_JOBS)?
        .range(prefix.as_slice()..end.as_slice())?
        .take(9)
        .map(|item| {
            let (key, value) = item?;
            Ok((
                key.value().to_vec(),
                decode_canonical_body::<ClientPublicationReference>(value.value())?,
            ))
        })
        .collect::<MailboxResult<Vec<_>>>()?;
    if selected.len() == 9
        && let Some((key, oldest)) = selected.iter().find(|(_, item)| item.job != row.job)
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
