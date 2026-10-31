//! Settings preserve root-bound services for active identities and unfinished restores.
use super::*;
use hub_core::ids::AccountId;

impl HubApp {
    /// Refuses removing a configured pin that current local account control still uses.
    /// Reading this policy grants no service or device authority and changes no placement.
    pub fn check_mailbox_catalog_change(&self, catalog: &MailboxCatalog) -> MailboxResult<()> {
        for account in accounts(self)? {
            check(self, account, catalog)?;
        }
        Ok(())
    }
}
pub(super) fn accounts(app: &HubApp) -> MailboxResult<std::collections::BTreeSet<AccountId>> {
    let accounts = app
        .store()
        .local_identity()?
        .map(|identity| identity.account_id())
        .into_iter()
        .chain(
            app.store()
                .pending_account_restore()?
                .map(|journal| journal.account_id),
        )
        .collect::<std::collections::BTreeSet<_>>();
    Ok(accounts)
}

fn check(app: &HubApp, account: AccountId, catalog: &MailboxCatalog) -> MailboxResult<()> {
    let repo = app.store().mailbox();
    if let Some(image) = repo.current_control_image(account)? {
        for locator in [&image.row().own_authority, &image.row().request_authority] {
            for route in locator.decode()?.routes.as_slice() {
                let store = route.decode()?.store.decode()?;
                if catalog
                    .pin(store.store_id)
                    .is_none_or(|pin| pin.service_key().into_bytes() != store.service_key)
                {
                    return Err(MailboxError::ConfigurationInUse);
                }
            }
        }
    }
    for store in repo.owned_store_headers(account)?.stores {
        let row = repo
            .store_control(account, store)?
            .ok_or(MailboxError::StateChanged)?;
        let roster = row.roster.decode()?;
        let pin = catalog.pin(store).ok_or(MailboxError::ConfigurationInUse)?;
        hub_crypto::mailbox::verify_roster(&roster, pin.service_key(), store, roster.allocation)
            .map_err(|_| MailboxError::ConfigurationInUse)?;
    }
    Ok(())
}
