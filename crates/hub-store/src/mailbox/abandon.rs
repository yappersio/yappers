//! An uninstalled restore releases its private transport state with its journal.
use super::*;
use hub_core::ids::AccountId;
use redb::ReadableTable;
type Remove = fn(&redb::WriteTransaction, schema::BytesTable, &[u8]) -> MailboxResult<()>;

pub(crate) fn abandon_in_write(
    tx: &redb::WriteTransaction,
    account: AccountId,
) -> crate::StoreResult<()> {
    clear(tx, account).map_err(|error| match error {
        MailboxError::Store(error) => error,
        MailboxError::Canonical(hub_core::codec::CanonicalWireError::Unknown(part))
        | MailboxError::Unsupported(part) => crate::StoreError::UnknownBody(part),
        _ => crate::StoreError::Corrupt("mailbox restore abandonment accounting"),
    })
}
fn clear(tx: &redb::WriteTransaction, account: AccountId) -> MailboxResult<()> {
    clear_control(tx, account)?;
    clear_records(tx, account)?;
    clear_sync(tx, account)?;
    for tag in [1, 2] {
        prefix(
            tx,
            schema::MAILBOX_ACQUISITION_BUDGETS,
            &[&[tag][..], account.as_bytes()].concat(),
            acquisition::MAX_BUDGET_ROWS as usize,
            |tx, table, key| {
                tx.open_table(table)?.remove(key)?;
                Ok(())
            },
        )?;
    }
    Ok(())
}
fn clear_control(tx: &redb::WriteTransaction, account: AccountId) -> MailboxResult<()> {
    let control = control::persistence::remove;
    let limit = control::persistence::MAX_CONTROL_ROWS as usize;
    // These are the control namespaces that recovery can install before identity finalization.
    for kind in [
        b"owner/".as_slice(),
        b"request-key/",
        b"authority-source/",
        b"request-source/",
        b"certificate/",
        b"recovered/",
        b"initial-setup/",
        b"enrollment/",
        b"slot-proposals/",
        b"control-revision/",
        b"sync-envelope/",
        b"sync-source/",
        b"request-discovery/",
    ] {
        prefix(
            tx,
            schema::MAILBOX_CONTROL,
            &[kind, account.as_bytes()].concat(),
            limit,
            control,
        )?;
    }
    for table in [
        schema::MAILBOX_TICKETS,
        schema::MAILBOX_STORE_CONTROL,
        schema::MAILBOX_RETAINED_SECRETS,
    ] {
        prefix(tx, table, account.as_bytes(), limit, control)?;
    }
    prefix(
        tx,
        schema::MAILBOX_STORE_CONTROL,
        &[b"removed-publisher/".as_slice(), account.as_bytes()].concat(),
        limit,
        control,
    )?;
    for kind in [b"ledger/".as_slice(), b"decision/", b"counts/"] {
        prefix(
            tx,
            schema::MAILBOX_OWN_GRANTS,
            &[kind, account.as_bytes()].concat(),
            limit,
            control,
        )?;
    }
    for tag in [0, 1, 2] {
        prefix(
            tx,
            schema::MAILBOX_AUTHORITIES,
            &[&[tag][..], account.as_bytes()].concat(),
            limit,
            control,
        )?;
    }
    Ok(())
}
fn clear_records(tx: &redb::WriteTransaction, account: AccountId) -> MailboxResult<()> {
    let staging = restore::storage::remove;
    let limit = restore::storage::MAX_ROWS as usize;
    for kind in [
        b"job/".as_slice(),
        b"publish/",
        b"publish-reference/",
        b"publication-release/",
        b"publication-release-cursor/",
        b"publication-confirmed/",
        b"publisher-download/",
        b"recovery-progress/",
    ] {
        prefix(
            tx,
            schema::MAILBOX_RESTORE_JOBS,
            &[kind, account.as_bytes()].concat(),
            limit,
            staging,
        )?;
    }
    prefix(
        tx,
        schema::MAILBOX_RESTORE_PAGES,
        account.as_bytes(),
        limit,
        staging,
    )?;
    Ok(())
}
fn clear_sync(tx: &redb::WriteTransaction, account: AccountId) -> MailboxResult<()> {
    for kind in [b"page/".as_slice(), b"cursor/", b"transfer-count/"] {
        prefix(
            tx,
            schema::MAILBOX_SYNC,
            &[kind, account.as_bytes()].concat(),
            sync_state::MAX_ROWS,
            |tx, _, key| sync_state::storage::remove(tx, key),
        )?;
    }
    Ok(())
}
fn prefix(
    tx: &redb::WriteTransaction,
    table: schema::BytesTable,
    prefix: &[u8],
    maximum: usize,
    remove: Remove,
) -> MailboxResult<()> {
    let mut keys = Vec::new();
    for item in tx.open_table(table)?.range(prefix..)?.take(maximum + 1) {
        let (key, _) = item?;
        if !key.value().starts_with(prefix) {
            break;
        }
        if keys.len() == maximum {
            return Err(MailboxError::Capacity(MailboxPool::Control));
        }
        keys.push(key.value().to_vec());
    }
    for key in keys {
        remove(tx, table, &key)?;
    }
    Ok(())
}
