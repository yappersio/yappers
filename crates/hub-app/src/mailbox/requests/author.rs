//! A user's outgoing R and both selected copies freeze before any transport call.
//! Creator retries return the original node/intent; they never author a lane event.
use super::*;
use crate::mailbox::tickets::{
    RequestDraft, TicketIssueError, compose_request, prepare_reply_grants,
};
use hub_core::{
    friend::{FriendRequestBody, FriendRequestBodyExtensions},
    ids::RelationshipEventId,
    mailbox::{request::FriendDiscovery, storage_types::client_request::ClientRequestIntent},
    relationship_publication::derive_relationship_mailbox_request_id,
    request_work::RequestWork,
};
use hub_crypto::{DeviceKeyBundle, EntropySource};

/// Ephemeral UI/owner input; only signed R and the existing intent are persisted.
pub struct RequestAuthorInput<'a> {
    /// Local account whose current device owns this explicit request action.
    pub account: hub_core::ids::AccountId,
    /// Request identity, peer, exact name/greeting and original corrected time.
    pub draft: RequestDraft<'a>,
    /// Replaceable live-request work; it never changes frozen R or its identity.
    pub work: Option<RequestWork>,
    /// Fresh trusted account-view admission supplied by the existing friend owner.
    pub growth: Option<hub_store::PreparedRelationshipGrowthAdmission>,
    /// Corrected current opportunity time; independent of R's frozen creation time.
    pub now_ms: u64,
}

/// Exact locally committed request, with no PacketId or delivery receipt.
pub struct AuthoredMailboxRequest {
    /// Current live carrier around the immutable signed R.
    pub body: FriendRequestBody,
    /// Requested-node identity, independent of lane slots and sequence numbers.
    pub node: RelationshipEventId,
    /// Original committed request/copy/seed/deadline bytes for mailbox delivery.
    pub intent: ClientRequestIntent,
}

/// Request composition never silently falls back to the retired packet producer.
#[derive(Debug, thiserror::Error)]
pub enum RequestAuthorError {
    /// Current grants, certificate, exact document or durable request state is absent/changed.
    #[error(transparent)]
    Repository(#[from] hub_store::mailbox::MailboxError),
    /// Current root-free ticket/request composition failed.
    #[error(transparent)]
    Ticket(Box<TicketIssueError>),
    /// Exact canonical evidence is malformed or requires future semantics.
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    /// A retained request is not signed by this exact creating device/generation.
    #[error("the pending request belongs to another creating device")]
    Creator,
    /// Original transport deadline passed or the local creator cancelled this intent.
    #[error("the original friend request is closed")]
    Closed,
}
impl From<TicketIssueError> for RequestAuthorError {
    fn from(error: TicketIssueError) -> Self {
        Self::Ticket(Box::new(error))
    }
}

/// Signs/finalizes a new request once, or returns the creating device's exact
/// retained request. It does no network I/O and cannot turn live EOF into UI state.
pub fn author_request(
    store: &hub_store::Store,
    device: &DeviceKeyBundle,
    input: RequestAuthorInput<'_>,
    pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
    entropy: &mut impl EntropySource,
) -> Result<AuthoredMailboxRequest, RequestAuthorError> {
    let account = input.account;
    store
        .mailbox()
        .check_current_device(account, device)
        .map_err(|error| repository("current creator", error))?;
    let intent = if let Some(intent) = store
        .mailbox()
        .request_intent(account, input.draft.request_id)?
    {
        use hub_core::mailbox::storage_types::client_request::RequestIntentPhase;
        if !matches!(
            intent.phase,
            RequestIntentPhase::OPEN | RequestIntentPhase::COMPLETE
        ) || input.now_ms >= intent.not_after
        {
            return Err(RequestAuthorError::Closed);
        }
        if intent.peer != input.draft.recipient {
            return Err(hub_store::mailbox::MailboxError::ImmutableConflict.into());
        }
        let request = intent.request.decode()?;
        if request.sender != account
            || request.recipient != intent.peer
            || request.request_id != intent.request_id
        {
            return Err(hub_store::mailbox::MailboxError::Integrity(
                "owned request intent identity",
            )
            .into());
        }
        let certificate = request.certificate.decode()?;
        if certificate.device_id != device.device_id()
            || certificate.device_generation != device.generation()
        {
            return Err(RequestAuthorError::Creator);
        }
        hub_crypto::mailbox::verify_request_author(&request, intent.peer, &certificate)
            .map_err(hub_store::mailbox::MailboxError::from)?;
        intent
    } else {
        let recipient = store
            .mailbox()
            .request_discovery(account, input.draft.recipient)?
            .ok_or_else(|| {
                repository(
                    "recipient discovery",
                    hub_store::mailbox::MailboxError::PendingAuthority,
                )
            })?;
        let recipient: FriendDiscovery = recipient.decode()?;
        let certificate = store
            .mailbox()
            .preferred_device_certificate(account, device.device_id())?
            .ok_or_else(|| {
                repository(
                    "creator certificate",
                    hub_store::mailbox::MailboxError::PendingAuthority,
                )
            })?
            .decode()?;
        if input.draft.created_at
            > input
                .now_ms
                .saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS)
            || input
                .draft
                .created_at
                .checked_add(hub_crypto::mailbox::REQUEST_LIFETIME_MS)
                .is_none_or(|deadline| input.now_ms >= deadline)
        {
            return Err(RequestAuthorError::Closed);
        }
        prepare_reply_grants(store, account, input.draft.recipient, device, &pins)?;
        let request = compose_request(store, account, device, &certificate, input.draft, &pins)?;
        let prepared = store
            .mailbox()
            .prepare_request_intent(request, &recipient, input.now_ms, pins, entropy)
            .map_err(|error| repository("intent preparation", error))?;
        let prepared = match input.growth {
            Some(growth) => prepared.with_growth_admission(growth),
            None => prepared,
        };
        #[cfg(test)]
        if crate::friend_test_hooks::here(crate::friend_test_hooks::Here::RequestPublicationRace) {
            return Err(hub_store::mailbox::MailboxError::from(
                hub_store::RelationshipStoreError::PublicationCasConflict,
            )
            .into());
        }
        store
            .mailbox()
            .persist_request_intent(prepared)
            .map_err(|error| repository("intent commit", error))?
    };
    let request = intent.request.decode()?;
    let node = derive_relationship_mailbox_request_id(&request)?;
    if store
        .relationships()
        .requested_node(account, intent.peer, node)
        .map_err(hub_store::mailbox::MailboxError::from)?
        .as_ref()
        != Some(&intent.request)
    {
        return Err(hub_store::mailbox::MailboxError::Integrity(
            "request intent has no exact document node",
        )
        .into());
    }
    Ok(AuthoredMailboxRequest {
        body: FriendRequestBody {
            request: intent.request.clone(),
            ext: FriendRequestBodyExtensions {
                work: input.work,
                ..Default::default()
            },
        },
        node,
        intent,
    })
}

#[cfg(test)]
pub(super) mod tests;

fn repository(stage: &'static str, error: hub_store::mailbox::MailboxError) -> RequestAuthorError {
    tracing::debug!(stage, %error, "friend request authoring did not complete");
    RequestAuthorError::Repository(error)
}
