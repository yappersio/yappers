//! Explicit request/accept actions freeze durable evidence and wake the existing transport owner.
//! Signed R has no packet identity; decision delivery requires current permitted receipt evidence.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use crate::{AcceptFriendRequestError, HubApp, LocalDeviceNode, LocalHubCardError};
use hub_core::{
    friend::FriendDisplayName,
    hub_card::HubCard,
    ids::{AccountId, DeliveryId, FriendRequestId, PacketId},
    request_work::RequestWork,
};
use hub_crypto::{
    EntropyError, EntropySource, OsEntropy, WorkError, friend_request_work_challenge,
};
use hub_net::IrohEndpoint;
use hub_store::{AccountViewCheckpointStoreError, LocalIdentity};

const FRIEND_DIRECT_WAIT: std::time::Duration = std::time::Duration::from_secs(3);

/// Local preparation spends the same budget as the optional direct opportunity.
async fn direct_opportunity<T>(
    deadline: tokio::time::Instant,
    operation: impl std::future::Future<Output = T>,
) -> Result<T, tokio::time::error::Elapsed> {
    tokio::time::timeout_at(deadline, operation).await
}

#[cfg(test)]
mod direct_window_tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn an_unresponsive_peer_gets_exactly_one_three_second_window() {
        let began = tokio::time::Instant::now();
        assert!(
            direct_opportunity(began + FRIEND_DIRECT_WAIT, std::future::pending::<()>())
                .await
                .is_err()
        );
        assert_eq!(began.elapsed(), std::time::Duration::from_secs(3));
    }

    #[tokio::test(start_paused = true)]
    async fn a_direct_answer_returns_without_spending_the_remaining_window() {
        let began = tokio::time::Instant::now();
        let answer = direct_opportunity(began + FRIEND_DIRECT_WAIT, async {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            42
        })
        .await
        .unwrap();
        assert_eq!(answer, 42);
        assert_eq!(began.elapsed(), std::time::Duration::from_secs(1));
    }
}

/// Bounded transport observation; it does not establish friendship or imply a request receipt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FriendDeliveryPath {
    /// A decision received a permitted current-intent recipient receipt.
    DirectReceipt,
    /// A request reached the friend's device live: its EOF came after the friend's device
    /// durably kept it (test 0.0.1 #52). Nothing about consent is inferred.
    DirectDelivered,
    /// At least one named store committed the exact frozen request or decision copy.
    MailboxSubmitted,
    /// Exact durable work remains pending for a later opportunity.
    Deferred,
    /// Durable first contact retries live; the friend's device must be online.
    DirectOnly,
    /// The recipient's pending-request window is full: it kept nothing, and the request is
    /// sent again later (R-FRIEND-6).
    RetryLater,
}

/// Local action identity and transport observation, with packet fields only for decisions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FriendControlDelivery {
    /// Account explicitly selected by the local action.
    pub peer_account: hub_core::ids::AccountId,
    /// Original logical request identity retained across retries.
    pub request_id: FriendRequestId,
    /// Packet delivery identity for a decision; a RequestPlain has none.
    pub delivery_id: Option<DeliveryId>,
    /// Actual decision PacketId; never derived or fabricated for a request.
    pub packet_id: Option<PacketId>,
    /// Transport observation with no inferred recipient consent.
    pub path: FriendDeliveryPath,
    /// Some current placement work encountered a scoped operational failure.
    pub delivery_state_degraded: bool,
}

mod request;
pub use request::send_friend_request;
pub(crate) use request::send_friend_request_on_endpoint;

/// L-05: work solved for one friend request: the id the request is made with, which the work
/// names with the UTC day it was solved on (`hub_crypto::friend_request_work_challenge`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FriendRequestWork {
    /// The id of the request the work is for.
    pub request_id: [u8; 16],
    /// The work.
    pub work: RequestWork,
    /// The difficulty it was solved at, for a request that keeps another id (F9).
    pub bits: u8,
}

/// Backlog item 7h: the work of `work_bits` a friend request from `sender` to `recipient`
/// carries, solved off the async runtime at `now_ms` for a fresh request id; none for `0`. A
/// sender solves it before it takes any lock, as it may take half a minute; dropping the future
/// stops the solver. The request is then made with that id ([`FriendRequestWork`]).
pub async fn solve_friend_request_work(
    sender: AccountId,
    recipient: AccountId,
    work_bits: u8,
    now_ms: u64,
) -> Result<Option<FriendRequestWork>, FriendControlOutboundError> {
    if work_bits == 0 {
        return Ok(None);
    }
    let mut request_id = [0; 16];
    OsEntropy.fill(&mut request_id)?;
    let challenge = friend_request_work_challenge(sender, recipient, &request_id, now_ms);
    let work = hub_net::solve_request_work(challenge, work_bits)
        .await?
        .ok_or(FriendControlOutboundError::WorkUnavailable)?;
    Ok(Some(FriendRequestWork {
        request_id,
        work,
        bits: work_bits,
    }))
}

/// F9: the work of `bits` for the request `request_id` from `sender` to `recipient` made at
/// `created_at_ms`, solved off the async runtime: for a pending request sent again as it is,
/// which keeps its own id, not the one its work was first solved for.
async fn solve_kept_request_work(
    sender: AccountId,
    recipient: AccountId,
    request_id: &[u8; 16],
    created_at_ms: u64,
    bits: u8,
) -> Result<RequestWork, FriendControlOutboundError> {
    let challenge = friend_request_work_challenge(sender, recipient, request_id, created_at_ms);
    hub_net::solve_request_work(challenge, bits)
        .await?
        .ok_or(FriendControlOutboundError::WorkUnavailable)
}

mod decision;
pub use decision::send_friend_accept;
pub(crate) use decision::send_friend_accept_on_endpoint;

pub(crate) fn pending_peer_account(
    app: &HubApp,
    local_account: hub_core::ids::AccountId,
    request_id: FriendRequestId,
) -> Result<hub_core::ids::AccountId, FriendControlOutboundError> {
    let (view, _) = app
        .friend_view(local_account, crate::SettleWait::Wait)
        .map_err(AcceptFriendRequestError::from)?;
    let mut matches = view
        .checkpoint()
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .filter(|contact| {
            // Test 0.0.1 #62: an ignored request may still be accepted.
            let inbound = contact.is_pending_inbound()
                || (contact.state == hub_core::wire::ContactState::IGNORED
                    && contact
                        .requested
                        .as_ref()
                        .is_some_and(|request| request.event_account == contact.peer_account));
            inbound && contact.request_id == Some(request_id)
        });
    let peer_account = matches
        .next()
        .map(|contact| contact.peer_account)
        .ok_or(FriendControlOutboundError::PendingRequestUnavailable)?;
    if matches.next().is_some() {
        return Err(FriendControlOutboundError::AmbiguousPendingRequest);
    }
    Ok(peer_account)
}

/// Typed foreground action failure; already committed work keeps its original durable identity.
#[derive(Debug, thiserror::Error)]
pub enum FriendControlOutboundError {
    /// Current request/peer capability bytes require understood canonical semantics.
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    /// Exact current invitation construction failed.
    #[error(transparent)]
    Invite(#[from] hub_core::friend_invite::FriendInviteError),
    /// Fresh complete requester authority could not be imported.
    #[error(transparent)]
    Discovery(Box<crate::FriendCodeResolutionError>),
    /// Root-free reply grant preparation could not complete.
    #[error(transparent)]
    Ticket(Box<crate::mailbox::tickets::TicketIssueError>),
    /// Local current control state is unavailable or changed.
    #[error(transparent)]
    Mailbox(Box<hub_store::mailbox::MailboxError>),
    /// Current pinned request placement remains pending without changing frozen R.
    #[error(transparent)]
    RequestNetwork(Box<crate::mailbox::requests::RequestNetworkError>),
    /// A current local signed live card is not available for the action.
    #[error("local HubCard is unavailable; publish hub-key first")]
    LocalHubCardUnavailable,
    /// The selected inbound pending requested node is unavailable.
    #[error("pending friendship request is unavailable")]
    PendingRequestUnavailable,
    /// The same request identity names more than one peer; none is selected implicitly.
    #[error("request id matches more than one pending friendship request")]
    AmbiguousPendingRequest,
    /// A validated current peer live card is unavailable.
    #[error("current peer HubCard is unavailable")]
    PeerHubCardUnavailable,
    /// Required current peer evidence needs a later foreground completion.
    #[error("the pending request's peer card has not synced to this device yet; retry later")]
    PendingPeerCardNotSynced,
    /// The original copy deadline could not be represented.
    #[error("mailbox copy expiry overflow")]
    MailboxExpiryOverflow,
    /// The bounded or cancelled solver produced no requested admission proof.
    #[error("the proof of work the peer asks could not be made")]
    WorkUnavailable,
    /// Purpose-bound admission work failed.
    #[error(transparent)]
    Work(#[from] WorkError),
    /// Signing, local consent or the atomic request/decision transaction failed.
    #[error(transparent)]
    Authoring(Box<AcceptFriendRequestError>),
    /// Current local card preparation failed.
    #[error(transparent)]
    LocalHubCard(#[from] LocalHubCardError),
    /// Signed endpoint hints could not be used under the existing routing policy.
    #[error(transparent)]
    EndpointHints(#[from] hub_net::EndpointHintError),
    /// The current account projection could not be loaded.
    #[error(transparent)]
    AccountView(#[from] AccountViewCheckpointStoreError),
    /// A durable verified live-route repository operation failed.
    #[error(transparent)]
    HubCardStore(#[from] hub_store::HubCardStoreError),
    /// Fresh local request or intent randomness was unavailable.
    #[error(transparent)]
    Entropy(#[from] EntropyError),
    /// Complete current account authority was unavailable.
    #[error(transparent)]
    ManifestAuthority(#[from] crate::ManifestAuthorityError),
}

impl From<AcceptFriendRequestError> for FriendControlOutboundError {
    fn from(error: AcceptFriendRequestError) -> Self {
        Self::Authoring(Box::new(error))
    }
}

impl From<crate::mailbox::requests::RequestNetworkError> for FriendControlOutboundError {
    fn from(error: crate::mailbox::requests::RequestNetworkError) -> Self {
        Self::RequestNetwork(Box::new(error))
    }
}

impl From<crate::FriendCodeResolutionError> for FriendControlOutboundError {
    fn from(error: crate::FriendCodeResolutionError) -> Self {
        Self::Discovery(Box::new(error))
    }
}
impl From<crate::mailbox::tickets::TicketIssueError> for FriendControlOutboundError {
    fn from(error: crate::mailbox::tickets::TicketIssueError) -> Self {
        Self::Ticket(Box::new(error))
    }
}
impl From<hub_store::mailbox::MailboxError> for FriendControlOutboundError {
    fn from(error: hub_store::mailbox::MailboxError) -> Self {
        Self::Mailbox(Box::new(error))
    }
}
