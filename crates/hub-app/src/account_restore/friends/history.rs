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
                Some(history) => FriendRecoveryResponse::from_history(
                    history
                        .friend_snapshot()
                        .ok_or(FriendRecoveryServiceError::Busy)?
                        .clone(),
                    history.governance(),
                    limit,
                ),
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
