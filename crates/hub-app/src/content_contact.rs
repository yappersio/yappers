//! Canonical current account-view accepted-contact gate for direct attachment
//! authoring/fetch and friend packets.
use std::{sync::Arc, time::Duration};

use crate::HubApp;
use hub_core::{ids::AccountId, wire::ContactState};

/// SW-19: how long a send waits to join another reader's account-view
/// rebuild before it fails as unavailable (retryable). Its own synchronous
/// rebuild has no end-to-end deadline. The desktop's DM send bounds its whole
/// try by it (MEDIUM-1).
pub const ACCOUNT_VIEW_WAIT: Duration = Duration::from_secs(5);

pub(crate) fn require_accepted_contact(
    app: &HubApp,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<(), ContentContactError> {
    // SW-19: evidence (a peer's governance after a thaw or a network
    // restart) drops the stored view until it is rebuilt; a send joins or
    // runs that rebuild, for a while, instead of failing at once or reading
    // the stale view. MEDIUM-1: work holding a lock others wait on reads the
    // stored view only (`with_stored_account_view`). MEDIUM-4: with no
    // current view, a contact the last published view accepted stands while
    // neither the account's own evidence nor the pair's has changed since --
    // a burst of other peers' evidence writes leaves no view to publish, and
    // no rebuild can end it; anything else needs the current view, as before.
    let views = app.store().account_views();
    match views
        .accepted_contact_status(local_account, peer_account)
        .map_err(hub_store::AccountViewCheckpointStoreError::Store)?
    {
        Some(true) => return Ok(()),
        Some(false) => return Err(ContentContactError::ContactNotAccepted),
        None => {}
    }
    let view = match views.current_view(local_account)? {
        Some(view) => Some(Arc::new(view)),
        None if views
            .accepted_contact_since_published(local_account, peer_account)
            .map_err(hub_store::AccountViewCheckpointStoreError::Store)? =>
        {
            return Ok(());
        }
        None if crate::account_view_publication::stored_account_view_only() => None,
        None => app.current_view_within(local_account, ACCOUNT_VIEW_WAIT)?,
    }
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
