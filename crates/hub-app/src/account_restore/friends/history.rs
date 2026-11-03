//! Retained friend history lookup runs behind a bounded worker after root proof admission.
//! No root key is opened; cancellation leaves the permit with its blocking work.
use hub_core::ids::{AccountId, IrohEndpointId};
use hub_net::friend_recovery::{
    FriendRecoveryHandler, FriendRecoveryResponse, FriendRecoveryService,
    FriendRecoveryServiceError, VerifiedFriendRecoveryRead,
};
use std::sync::Arc;

/// Friend-held complete history provider, separate from mailbox custody and live delivery.
pub(crate) struct FriendHistoryService {
    app: Arc<crate::HubApp>,
    local: AccountId,
    endpoint: IrohEndpointId,
    workers: Arc<tokio::sync::Semaphore>,
}
impl std::fmt::Debug for FriendHistoryService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FriendHistoryService")
            .finish_non_exhaustive()
    }
}
impl FriendRecoveryService for FriendHistoryService {
    fn local_account(&self) -> AccountId {
        self.local
    }
    async fn read(
        &self,
        request: VerifiedFriendRecoveryRead,
    ) -> Result<FriendRecoveryResponse, FriendRecoveryServiceError> {
        let permit = Arc::clone(&self.workers)
            .try_acquire_owned()
            .map_err(|_| FriendRecoveryServiceError::Busy)?;
        let request = request.into_request();
        let app = Arc::clone(&self.app);
        let local = self.local;
        let endpoint = self.endpoint;
        let claimant = request.unsigned.claimant_endpoint_id;
        let limit = request.unsigned.limit;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let history = app
                .store()
                .prepare_peer_account_restore_history(local, &request, claimant, endpoint)
                .map_err(|_| FriendRecoveryServiceError::Busy)?;
            match history {
                Some(history) => {
                    let mut snapshot = history
                        .friend_snapshot()
                        .ok_or(FriendRecoveryServiceError::Busy)?
                        .clone();
                    let accepted = request.unsigned.ext.friend_discovery == Some(true)
                        && app.current_account_view(local).ok().is_some_and(|view| {
                            view.snapshot
                                .id_body
                                .contacts
                                .as_slice()
                                .iter()
                                .any(|contact| {
                                    contact.peer_account == request.unsigned.account_id
                                        && contact.state == hub_core::wire::ContactState::ACCEPTED
                                })
                        });
                    if accepted
                        && let Ok(catalog) = app.mailbox_catalog()
                        && let Ok(discovery) =
                            crate::mailbox::codes::own_discovery(app.store(), local, "", |id| {
                                catalog.pin(id).map(|pin| pin.service_key())
                            })
                    {
                        snapshot.ext.friend_discovery =
                            hub_core::codec::CanonicalBytes::from_value(&discovery).ok();
                    }
                    FriendRecoveryResponse::from_history(snapshot, history.governance(), limit)
                }
                None => Ok(FriendRecoveryResponse::NotFound),
            }
        })
        .await
        .map_err(|_| FriendRecoveryServiceError::Busy)?
    }
}

/// Uses the existing account endpoint and held peer history with four bounded workers.
pub(crate) fn history_handler(
    app: Arc<crate::HubApp>,
    local: AccountId,
    endpoint: IrohEndpointId,
) -> FriendRecoveryHandler<FriendHistoryService> {
    FriendRecoveryHandler::new(FriendHistoryService {
        app,
        local,
        endpoint,
        workers: Arc::new(tokio::sync::Semaphore::new(4)),
    })
}
