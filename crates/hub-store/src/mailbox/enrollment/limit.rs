//! A full root-bound pair refuses outside targets before advisory or signed writes.
use super::*;
impl MailboxRepository<'_> {
    /// Refuses an outside source before signup/proposals can change a full root-bound pair.
    pub fn check_store_enrollment_limit(
        &self,
        account: AccountId,
        store: StoreId,
    ) -> MailboxResult<()> {
        if let Some(owner) = self.current_control_image(account)?
            && check_pair(&owner.row().own_authority.decode()?, store).is_err()
            && !allows(
                self.mailbox_check(account, store)?,
                owner.row().authority_epoch,
            )
        {
            return Err(MailboxError::StoreLimit);
        }
        Ok(())
    }
}

fn allows(
    check: Option<hub_core::mailbox::storage_types::client_enrollment::ClientMailboxCheck>,
    generation: u32,
) -> bool {
    check.is_some_and(|check| {
        check.confirmed
            && check.source_generation == generation
            && check.passed == 63
            && !check.cleanup_pending
    })
}

pub(super) fn check_pair_in_write(
    tx: &redb::WriteTransaction,
    account: AccountId,
    store: StoreId,
    owner: &hub_core::mailbox::storage_types::client_control::ClientControlRow,
) -> MailboxResult<()> {
    if check_pair(&owner.own_authority.decode()?, store).is_ok() {
        return Ok(());
    }
    let key = [account.as_bytes().as_slice(), store.as_bytes().as_slice()].concat();
    let check = tx
        .open_table(schema::MAILBOX_CHECKS)?
        .get(key.as_slice())?
        .map(|value| decode_canonical_body(value.value()))
        .transpose()?;
    if allows(check, owner.authority_epoch) {
        Ok(())
    } else {
        Err(MailboxError::StoreLimit)
    }
}
pub(super) fn check_pair(
    locator: &hub_core::mailbox::authority::AuthorityLocator,
    store: StoreId,
) -> MailboxResult<()> {
    let stores = locator
        .routes
        .as_slice()
        .iter()
        .map(|route| route.decode()?.store.decode().map(|intro| intro.store_id))
        .collect::<Result<Vec<_>, _>>()?;
    if stores.len() == 2 && !stores.contains(&store) {
        return Err(MailboxError::StoreLimit);
    }
    Ok(())
}
