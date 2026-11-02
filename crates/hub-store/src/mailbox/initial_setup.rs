//! Fresh identity installation records one durable setup intent, consumed with its first owner image.
//! Missing or completed intent never authorizes reseeding an existing account.
use super::{MailboxError, MailboxRepository, MailboxResult, schema};
use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    ids::{AccountId, GovernanceOpId},
    mailbox::storage_types::client_control::ClientInitialSetup,
};
use redb::{ReadableDatabase, ReadableTable};
#[cfg(test)]
mod tests;

fn key(account: AccountId) -> Vec<u8> {
    [b"initial-setup/".as_slice(), account.as_bytes()].concat()
}

/// Called only while the fresh identity journal still owns installation.
pub(crate) fn record(
    store: &crate::Store,
    identity: &crate::LocalIdentity,
    authorization: GovernanceOpId,
) -> crate::StoreResult<()> {
    let row = ClientInitialSetup {
        account: identity.account_id(),
        device: identity.device_id(),
        generation: identity.device_generation(),
        authorization: authorization.into_bytes(),
        completed: false,
        ext: Default::default(),
    };
    let tx = crate::durable_write(&store.database())?;
    let table = tx.open_table(schema::MAILBOX_CONTROL)?;
    if let Some(old) = table
        .get(key(row.account).as_slice())?
        .map(|v| v.value().to_vec())
    {
        let old: ClientInitialSetup = decode_canonical_body(&old).map_err(canonical)?;
        if old.account != row.account
            || old.device != row.device
            || old.generation != row.generation
            || old.authorization != row.authorization
        {
            return Err(crate::StoreError::IdentityInitConflict);
        }
        return Ok(());
    }
    drop(table);
    super::control::persistence::put(
        &tx,
        schema::MAILBOX_CONTROL,
        &key(row.account),
        &encode_canonical_body(&row).map_err(canonical)?,
    )
    .map_err(store_error)?;
    tx.commit()?;
    Ok(())
}
impl MailboxRepository<'_> {
    /// Reads creation-owned setup intent without inferring it from sparse current account data.
    pub fn initial_setup(&self, account: AccountId) -> MailboxResult<Option<ClientInitialSetup>> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::MAILBOX_CONTROL)?;
        let row: Option<ClientInitialSetup> = table
            .get(key(account).as_slice())?
            .map(|value| decode_canonical_body(value.value()))
            .transpose()?;
        if row.as_ref().is_some_and(|row| row.account != account) {
            return Err(MailboxError::Integrity("initial setup account"));
        }
        Ok(row)
    }
}
/// The verified image and terminal permission commit in the same durable writer.
pub(crate) fn complete(tx: &redb::WriteTransaction, account: AccountId) -> MailboxResult<()> {
    let table = tx.open_table(schema::MAILBOX_CONTROL)?;
    let Some(mut row): Option<ClientInitialSetup> = table
        .get(key(account).as_slice())?
        .map(|value| decode_canonical_body(value.value()))
        .transpose()?
    else {
        return Ok(());
    };
    if row.account != account {
        return Err(MailboxError::Integrity("initial setup account"));
    }
    if !row.completed {
        row.completed = true;
        drop(table);
        super::control::persistence::put(
            tx,
            schema::MAILBOX_CONTROL,
            &key(account),
            &encode_canonical_body(&row)?,
        )?;
    }
    Ok(())
}
fn canonical(error: CanonicalWireError) -> crate::StoreError {
    match error {
        CanonicalWireError::Unknown(part) => crate::StoreError::UnknownBody(part),
        _ => crate::StoreError::Corrupt("initial mailbox setup intent"),
    }
}

fn store_error(error: MailboxError) -> crate::StoreError {
    match error {
        MailboxError::Store(error) => error,
        MailboxError::Canonical(error) => canonical(error),
        MailboxError::Unsupported(part) => crate::StoreError::UnknownBody(part),
        MailboxError::Capacity(_) => crate::StoreError::ControlCapacity,
        MailboxError::Integrity(reason) => crate::StoreError::Corrupt(reason),
        _ => crate::StoreError::IdentityInitConflict,
    }
}
