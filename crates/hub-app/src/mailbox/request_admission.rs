//! Foreground verified-request admission uses the current account view and shared
//! bounded disk lane. Raw stages never call this owner or enter DeviceSync (I15).
use crate::{HubApp, SettleWait};
use hub_core::mailbox::storage_types::client_ticket::ClientControlSemanticRow;
use hub_crypto::DeviceKeyBundle;
use hub_store::mailbox::{MailboxError, MailboxPool, requests::IncomingRequestCommit};
use std::sync::Arc;
mod state;
#[cfg(test)]
mod tests;

/// Local publication observation; neither case means the recipient accepted R.
pub enum RequestAdmission {
    /// Exact R now belongs to the relationship document and sibling sync.
    Published {
        /// The existing projection owner also completed its current local fold.
        projection_ready: bool,
    },
    /// Current local policy consumed R without publishing it to siblings.
    Blocked,
    /// The exact local event was consumed without adding a document node.
    Rejected,
    /// Unchanged authority/frontier/window inputs grant no new admission work.
    Deferred,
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
    device: Arc<DeviceKeyBundle>,
) -> Result<RequestAdmission, RequestAdmissionError> {
    let (account, peer) = (event.account, event.peer);
    let result = admit_verified_request_once(Arc::clone(&app), event, now_ms, lease, device).await;
    log_admission(&app, account, peer, &result);
    result
}

/// Test 0.0.1 #62: each admission outcome shows in the log, with the contact it left, so a
/// request that never showed can be traced (admitted, ignored sender, dropped, deferred).
/// Only the outcome and reason are logged: the peer's account prefix would tell anyone
/// reading a shared log whom the user blocked or ignored.
fn log_admission(
    app: &HubApp,
    account: hub_core::ids::AccountId,
    peer: hub_core::ids::AccountId,
    result: &Result<RequestAdmission, RequestAdmissionError>,
) {
    match result {
        Ok(RequestAdmission::Published { .. }) => {
            let contact = app
                .friend_view(account, SettleWait::Skip)
                .ok()
                .and_then(|(view, _)| {
                    view.checkpoint()
                        .snapshot
                        .id_body
                        .contacts
                        .as_slice()
                        .iter()
                        .find(|contact| contact.peer_account == peer)
                        .map(|contact| contact.state)
                });
            let outcome = match contact {
                Some(hub_core::wire::ContactState::IGNORED) => "ignored_sender",
                Some(hub_core::wire::ContactState::ACCEPTED) => "already_friends",
                Some(hub_core::wire::ContactState::PENDING) => "admitted",
                _ => "admitted_without_contact",
            };
            tracing::info!(outcome, "friend request: admission");
        }
        Ok(RequestAdmission::Blocked) => tracing::info!(
            outcome = "dropped",
            reason = "blocked",
            "friend request: admission"
        ),
        Ok(RequestAdmission::Rejected) => tracing::info!(
            outcome = "dropped",
            reason = "expired_or_rejected",
            "friend request: admission"
        ),
        Ok(RequestAdmission::Deferred) => tracing::info!(
            outcome = "deferred",
            reason = "unchanged_inputs",
            "friend request: admission"
        ),
        Err(error) => tracing::info!(
            outcome = "deferred", reason = %error, "friend request: admission"
        ),
    }
}

async fn admit_verified_request_once(
    app: Arc<HubApp>,
    event: ClientControlSemanticRow,
    now_ms: u64,
    lease: super::fetch::FetchLease,
    device: Arc<DeviceKeyBundle>,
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
        let now = now_ms.saturating_add(u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX));
        if now >= event.not_after {
            app.store().mailbox().reject_control_event(&event).map_err(Box::new)?;
            return Ok(RequestAdmission::Rejected);
        }
        let catalog = app.mailbox_catalog().map_err(Box::new)?;
        let inputs = match app.store().mailbox().request_admission_inputs(&event, catalog.fingerprint()) {
            Ok(inputs) => inputs,
            Err(error) => return state::failed(&app, &event, None, error),
        };
        match state::early(&app, &event, inputs, &catalog) {
            Ok(Some(result)) => return Ok(result),
            Ok(None) => {},
            Err(error) => return state::failed(&app, &event, Some(inputs), error),
        }
        // Trusting a new historical anchor may invalidate this account-view proof once.
        let mut refresh = true;
        let result = loop {
            let (view, receipt) = app
                .friend_view(event.account, SettleWait::Skip)
                .map_err(Box::new)?;
            let now =
                now_ms.saturating_add(u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX));
            #[cfg(test)]
            app.request_admission_preparations.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let prepare = |view: &hub_viewbase::ValidatedAccountViewCheckpoint,
                           receipt: &hub_store::PublishedAccountViewReceipt| {
                app.store()
                    .mailbox()
                    .prepare_incoming_request(&event, receipt, view, now, |store| {
                        catalog.pin(store).map(|pin| pin.service_key())
                    })
                    .and_then(|prepared| app.store().mailbox().commit_incoming_request(prepared))
            };
            let mut result = prepare(&view, &receipt);
            if matches!(
                result,
                Err(MailboxError::Capacity(MailboxPool::Control))
            ) {
                // A stranger fleet filled the unanswered window. Retire the oldest pending
                // request through the same signed IGNORE+RETIRE, then admit this peer against
                // the projection that now has room.
                match app.friend_private_decisions().evict_oldest_pending_for_incoming(
                    &device,
                    event.peer,
                    now,
                    SettleWait::Wait,
                ) {
                    Ok(true) => {
                        let (view, receipt) = app
                            .friend_view(event.account, SettleWait::Skip)
                            .map_err(Box::new)?;
                        result = prepare(&view, &receipt);
                    }
                    Ok(false) | Err(_) => {}
                }
            }
            if refresh
                && matches!(&result, Err(MailboxError::Relationship(error))
                    if matches!(error.as_ref(), hub_store::RelationshipStoreError::RetirementCasConflict))
            {
                refresh = false;
                continue;
            }
            break match result {
                Ok(result) => result,
                Err(error) => return state::failed(&app, &event, Some(inputs), error),
            };
        };
        match result {
            IncomingRequestCommit::Blocked => Ok(RequestAdmission::Blocked),
            IncomingRequestCommit::Published(_) => {
                let projection_ready = app.account_view_after_write(event.account).is_ok();
                app.notify_account_state_changed(event.account);
                // The pending window may have grown past a level of work (backlog item 7h).
                app.signal_friend_request_window();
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
