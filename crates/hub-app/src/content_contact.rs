//! Current account-view contact gate for direct attachment authoring/fetch.
use crate::HubApp;
use hub_core::{ids::AccountId, wire::ContactState};
pub(crate) fn require_accepted_contact(
    app: &HubApp,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<(), ContentContactError> {
    let view = app
        .store()
        .account_views()
        .current_view(local_account)?
        .ok_or(ContentContactError::AccountViewUnavailable)?;
    let accepted = view
        .contact(peer_account)
        .is_some_and(|contact| contact.state == ContactState::ACCEPTED);
    if accepted {
        Ok(())
    } else {
        Err(ContentContactError::ContactNotAccepted)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ContentContactError {
    #[error("current account view is unavailable")]
    AccountViewUnavailable,
    #[error("content sender is no longer an Accepted contact")]
    ContactNotAccepted,
    #[error(transparent)]
    AccountView(Box<hub_store::AccountViewCheckpointStoreError>),
}
impl From<hub_store::AccountViewCheckpointStoreError> for ContentContactError {
    fn from(error: hub_store::AccountViewCheckpointStoreError) -> Self {
        Self::AccountView(Box::new(error))
    }
}
