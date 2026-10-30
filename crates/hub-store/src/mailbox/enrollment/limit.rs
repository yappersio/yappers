//! A full root-bound pair refuses outside targets before advisory or signed writes.
use super::*;
impl MailboxRepository<'_> {
    /// Refuses an outside source before signup/proposals can change a full root-bound pair.
    pub fn check_store_enrollment_limit(
        &self,
        account: AccountId,
        store: StoreId,
    ) -> MailboxResult<()> {
        if let Some(owner) = self.current_control_image(account)? {
            check_pair(&owner.row().own_authority.decode()?, store)?;
        }
        Ok(())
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
