//! Foreground verified-request admission uses the current account view and shared
//! bounded disk lane. Raw stages never call this owner or enter DeviceSync (I15).
use crate::{HubApp, SettleWait};
use hub_core::mailbox::storage_types::client_ticket::ClientControlSemanticRow;
use hub_store::mailbox::{MailboxError, requests::IncomingRequestCommit};
use std::sync::Arc;

/// Local publication observation; neither case means the recipient accepted R.
pub enum RequestAdmission {
    /// Exact R now belongs to the relationship document and sibling sync.
    Published {
        /// The existing projection owner also completed its current local fold.
        projection_ready: bool,
    },
    /// Current local policy consumed R without publishing it to siblings.
    Blocked,
}

/// A deferred request keeps its exact local evidence for a later foreground turn.
#[derive(Debug, thiserror::Error)]
pub enum RequestAdmissionError {
    /// Shared disk allowance is occupied; no detached unbounded task is created.
    #[error("request admission allowance is occupied")]
    Busy,
    /// Exact request, authority, block or projection state changed/refused admission.
    #[error(transparent)]
    Repository(#[from] Box<MailboxError>),
    /// Current account-view or existing friend action admission could not complete.
    #[error(transparent)]
    Contact(#[from] Box<crate::AcceptFriendRequestError>),
    /// A current account view could not be rebuilt without missing evidence.
    #[error(transparent)]
    Projection(#[from] Box<crate::RebuildAccountViewError>),
    /// The bounded disk worker did not complete.
    #[error("request admission worker failed")]
    Worker,
}

/// Consumes one verified local event during an existing foreground opportunity.
/// Cancellation retains the permit until the actual blocking transaction ends.
/// Full windows/missing evidence remain local; callers continue unrelated peers.
pub async fn admit_verified_request(
    app: Arc<HubApp>,
    event: ClientControlSemanticRow,
    now_ms: u64,
    lease: super::fetch::FetchLease,
) -> Result<RequestAdmission, RequestAdmissionError> {
    let resources = app
        .mailbox_resources
        .get(event.account)
        .map_err(|_| RequestAdmissionError::Busy)?;
    let permit = Arc::clone(&resources.setup)
        .try_acquire_owned()
        .map_err(|_| RequestAdmissionError::Busy)?;
    let began = std::time::Instant::now();
    tokio::task::spawn_blocking(move || {
        let (_permit, _lease) = (permit, lease);
        let _slot = app
            .reserve_friend_action(event.account, event.peer)
            .map_err(Box::new)?;
        // Trusting a new historical anchor may invalidate this account-view proof once.
        let mut refresh = true;
        let result = loop {
            let (view, receipt) = app
                .friend_view(event.account, SettleWait::Skip)
                .map_err(Box::new)?;
            let catalog = app.mailbox_catalog().map_err(Box::new)?;
            let now =
                now_ms.saturating_add(u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX));
            let result = app
                .store()
                .mailbox()
                .prepare_incoming_request(&event, &receipt, &view, now, |store| {
                    catalog.pin(store).map(|pin| pin.service_key())
                })
                .and_then(|prepared| app.store().mailbox().commit_incoming_request(prepared));
            if refresh
                && matches!(&result, Err(MailboxError::Relationship(error))
                    if matches!(error.as_ref(), hub_store::RelationshipStoreError::RetirementCasConflict))
            {
                refresh = false;
                continue;
            }
            break result.map_err(Box::new)?;
        };
        match result {
            IncomingRequestCommit::Blocked => Ok(RequestAdmission::Blocked),
            IncomingRequestCommit::Published(_) => {
                let projection_ready = app.account_view_after_write(event.account).is_ok();
                app.notify_account_state_changed(event.account);
                app.schedule_friend_resync(event.account, event.peer);
                let _ = app.publish_state_invalidation(
                    event.account,
                    [crate::StateInvalidationScope::Activity],
                );
                Ok(RequestAdmission::Published { projection_ready })
            }
        }
    })
    .await
    .map_err(|_| RequestAdmissionError::Worker)?
}
