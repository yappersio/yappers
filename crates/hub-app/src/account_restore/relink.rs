//! Re-linking with friends after a restore from the recovery words (REC-11, rank 35).
//!
//! A restored device that found no backup holds no friendship, while its friends still hold it
//! as an accepted friend. Comparable apps let the friends' side vouch for the friendship; here
//! the friends prove it the way the restore already trusts them: a friend whose restore hint
//! carries a valid holder proof holds this account's restore grant, which only this account's
//! root issues, and only to an accepted contact (`friends`). For each such proven friend that is
//! not a contact here, this device asks for the friend's own invite with a root-signed RELINK
//! (the friend answers only while it still holds this account as an accepted, unblocked friend)
//! and sends it an ordinary friend request. The friend's re-sync (`crate::friend_resync`)
//! answers that request with its acceptance and a copy of this account's own earlier events,
//! so the friendship comes back without a manual re-add.
//!
//! Nothing here marks a friendship accepted: only the friend's signed acceptance does, through
//! the ordinary acceptance path. A request reaches only an account the root once granted, and a
//! friend that no longer holds this account gets nothing it could accept unasked (NOT_HELD).
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use hub_core::{friend::FriendDisplayName, ids::AccountId, wire::ContactState};
use hub_crypto::{DeviceKeyBundle, RootSigningKey};
use hub_net::{IrohEndpoint, IrohEndpointAddr};
use hub_store::LocalIdentity;

use crate::HubApp;

/// How long one re-link, the invite fetch and the request delivery included, may take.
const RELINK_TIMEOUT: Duration = Duration::from_secs(60);

/// The proven friends a restore met before its account was ready, kept for the backup search to
/// re-link once the account network runs. In memory: a friend met again re-proves itself.
#[derive(Default)]
pub(crate) struct ProvenHolders(Mutex<Vec<(IrohEndpointAddr, AccountId)>>);

impl ProvenHolders {
    /// Keeps `holder`, reached at `address`, once; at most the rendezvous admits.
    pub(crate) fn note(&self, address: IrohEndpointAddr, holder: AccountId) {
        let mut holders = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if holders.len() < super::friends::MAX_RENDEZVOUS_HOLDERS
            && !holders.iter().any(|(_, known)| *known == holder)
        {
            holders.push((address, holder));
        }
    }

    /// Every holder kept so far; the list is emptied.
    pub(crate) fn take(&self) -> Vec<(IrohEndpointAddr, AccountId)> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// What one re-link with a proven friend did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RelinkOutcome {
    /// The friend is already a contact here (accepted, pending or blocked): nothing to do.
    NotNeeded,
    /// The friend no longer holds this account as a friend, or holds no invite.
    NotFriend,
    /// A friend request went to the friend; its re-sync answers it.
    Requested,
    /// The friend's device did not answer, or its invite or the request failed.
    Failed,
}

/// How long a failed re-link waits before each next attempt. Real-network rank 35: the friend's
/// device answers the restoring device's backup ask at the same moment, and refuses or drops the
/// re-link's second connection (its per-peer inbound limit); once the ask ended it answers.
const RELINK_RETRY_DELAYS: [Duration; 2] = [Duration::from_secs(3), Duration::from_secs(10)];

/// The wait before re-linking again after `outcome` on the `attempt`-th try (from zero); `None`
/// when the outcome stands: anything but a failure, or the last try.
pub(crate) fn retry_after(outcome: RelinkOutcome, attempt: usize) -> Option<Duration> {
    (outcome == RelinkOutcome::Failed)
        .then(|| RELINK_RETRY_DELAYS.get(attempt).copied())
        .flatten()
}

/// Whether `holder` needs a re-link: no contact row of any state here and no block.
pub(crate) fn needs_relink(app: &HubApp, local: AccountId, holder: AccountId) -> bool {
    if holder == local
        || app
            .account_block(local, holder)
            .is_ok_and(|block| block.is_some())
    {
        return false;
    }
    app.current_view(local).is_ok_and(|view| {
        view.contact(holder).is_none_or(|contact| {
            !matches!(
                contact.state,
                ContactState::ACCEPTED
                    | ContactState::PENDING
                    | ContactState::IGNORED
                    | ContactState::BLOCKED
            )
        })
    })
}

/// Re-links with the proven friend `holder` at `candidate` (see the module doc).
pub(crate) async fn relink_holder(
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    identity: LocalIdentity,
    device: &Arc<DeviceKeyBundle>,
    root: &RootSigningKey,
    candidate: IrohEndpointAddr,
    holder: AccountId,
) -> RelinkOutcome {
    let local = identity.account_id();
    if root.account_id() != local || !needs_relink(app, local, holder) {
        return RelinkOutcome::NotNeeded;
    }
    let attempt = async {
        let Some(invite) = crate::account_backup_buddies::fetch_relink_invite(
            endpoint,
            candidate,
            root,
            identity.iroh_endpoint_id(),
            holder,
        )
        .await
        .map_err(|error| tracing::info!(%error, "restore: a friend's invite was not fetched"))?
        else {
            return Ok(RelinkOutcome::NotFriend);
        };
        let peer = crate::friend_code_resolution::import_friend_invite_on_endpoint(
            app, endpoint, local, &invite,
        )
        .await
        .map_err(|error| tracing::info!(%error, "restore: a friend's invite did not import"))?;
        if peer.imported().card().unsigned.account_id != holder {
            return Err(());
        }
        let name = app.short_codes().local_label(local).unwrap_or_default();
        let display_name = FriendDisplayName::new(name).map_err(|_| ())?;
        crate::friend_request_outbound::send_friend_request_on_endpoint(
            app,
            identity,
            endpoint,
            Arc::clone(device),
            peer.imported().card(),
            display_name,
            None,
            hub_core::time::unix_now_ms_saturating(),
        )
        .await
        .map_err(|error| tracing::info!(%error, "restore: the re-link request failed"))?;
        Ok(RelinkOutcome::Requested)
    };
    let outcome = match tokio::time::timeout(RELINK_TIMEOUT, attempt).await {
        Ok(Ok(outcome)) => outcome,
        Ok(Err(())) | Err(_) => RelinkOutcome::Failed,
    };
    tracing::info!(?holder, ?outcome, "restore: re-link with a proven friend");
    outcome
}

#[cfg(test)]
mod tests {
    use super::{RELINK_RETRY_DELAYS, RelinkOutcome, retry_after};

    /// A failed re-link is tried again a bounded twice; any other outcome stands at once.
    #[test]
    fn only_a_failed_relink_is_tried_again_and_only_twice() {
        assert_eq!(
            retry_after(RelinkOutcome::Failed, 0),
            Some(RELINK_RETRY_DELAYS[0])
        );
        assert_eq!(
            retry_after(RelinkOutcome::Failed, 1),
            Some(RELINK_RETRY_DELAYS[1])
        );
        assert_eq!(retry_after(RelinkOutcome::Failed, 2), None);
        for outcome in [
            RelinkOutcome::Requested,
            RelinkOutcome::NotFriend,
            RelinkOutcome::NotNeeded,
        ] {
            assert_eq!(retry_after(outcome, 0), None);
        }
    }
}
