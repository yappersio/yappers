//! Current pending or accepted consent permits reply capability activation only in the
//! same writer as a new matching signed local acceptance (I15/I34).
use super::*;
use hub_core::{
    ids::{FriendRequestId, RelationshipEventId},
    mailbox::request::RequestPlain,
    relationship::{RelationshipContactAccepted, SignedRelationshipEvent},
    relationship_publication::derive_relationship_mailbox_request_id,
    wire::{ContactState, RelationshipEventKind},
};
use hub_viewbase::ValidatedAccountViewCheckpoint;

/// Ephemeral current-view and current-sender inputs for a user's acceptance action.
pub struct RequestAcceptance<'a> {
    /// Exact signed R already present in the recipient's relationship document.
    pub request: &'a RequestPlain,
    /// Fresh complete sender authority fetched by the foreground accept owner.
    pub latest: &'a ValidatedMailboxAuthority,
    /// Receipt proving this exact current projection was locally published.
    pub receipt: &'a crate::PublishedAccountViewReceipt,
    /// Current model projection showing this exact R pending, or the same peer already accepted.
    pub checkpoint: &'a ValidatedAccountViewCheckpoint,
    /// Corrected current acceptance time, in Unix milliseconds.
    pub now_ms: u64,
}

/// Closed current-consent/ticket plan; it cannot be installed as a standalone ticket.
pub struct PreparedRequestAcceptance {
    account: AccountId,
    peer: AccountId,
    request: FriendRequestId,
    node: RelationshipEventId,
    evidence: crate::account_view::PreparedAccountEvidenceCas,
    ticket: PreparedTicket,
}
impl MailboxRepository<'_> {
    /// Prepares a reply ticket without installing it. Local retirement can only
    /// be lifted by a new matching acceptance under this fresh consent
    /// proof; remote TicketExchange/recovery refreshes keep their existing fences.
    pub fn prepare_request_acceptance(
        &self,
        input: RequestAcceptance<'_>,
        pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
    ) -> MailboxResult<PreparedRequestAcceptance> {
        let request = input.request;
        let account = request.recipient;
        let peer = request.sender;
        let node = derive_relationship_mailbox_request_id(request)?;
        let request_id = FriendRequestId::from_bytes(request.request_id);
        if input.checkpoint.checkpoint().account_id != account
            || input.latest.account() != peer
            || !input
                .checkpoint
                .checkpoint()
                .snapshot
                .id_body
                .contacts
                .as_slice()
                .iter()
                .any(|contact| {
                    contact.peer_account == peer
                        && (contact.state == ContactState::ACCEPTED
                            || (contact.state == ContactState::PENDING
                                && contact.request_id == Some(request_id)
                                && contact.requested.as_ref().is_some_and(|requested| {
                                    requested.event_account == peer && requested.event_id == node
                                })))
                })
        {
            return Err(MailboxError::StateChanged);
        }
        let exact = self
            .store
            .relationships()
            .requested_node(account, peer, node)?
            .ok_or(MailboxError::NotFound)?;
        if exact.as_bytes() != encode_canonical_body(request)? {
            return Err(MailboxError::ImmutableConflict);
        }
        if request.created_at
            > input
                .now_ms
                .saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS)
            || request
                .created_at
                .checked_add(hub_crypto::mailbox::REQUEST_LIFETIME_MS)
                .is_none_or(|deadline| input.now_ms >= deadline)
        {
            return Err(MailboxError::InvalidInput("request acceptance lifetime"));
        }
        hub_crypto::mailbox::verify_request_for_current_manifest(
            request,
            account,
            input
                .latest
                .manifest()
                .map_err(|_| MailboxError::PendingAuthority)?,
            pins,
        )?;
        let evidence = self
            .store
            .account_views()
            .prepare_current_checkpoint_cas(input.receipt, input.checkpoint)
            .map_err(|_| MailboxError::StateChanged)?;
        let ticket = self.prepare_checked_ticket(
            account,
            request.reply_ticket.clone(),
            request.authority.clone(),
            Some(request.certificate.clone()),
            Some(request.sender_bootstrap.clone()),
            TicketSource {
                latest: input.latest,
                candidate: None,
                reaccept: true,
            },
        )?;
        Ok(PreparedRequestAcceptance {
            account,
            peer,
            request: request_id,
            node,
            evidence,
            ticket,
        })
    }
}

pub(crate) fn check_request_acceptance_in_write(
    store: &crate::Store,
    tx: &redb::WriteTransaction,
    plan: &PreparedRequestAcceptance,
    event: &SignedRelationshipEvent,
) -> MailboxResult<()> {
    if store.database_generation() != plan.ticket.generation {
        return Err(MailboxError::StateChanged);
    }
    let body = &event.unsigned.id_body;
    if body.account_id != plan.account
        || body.peer_account != plan.peer
        || body.event_kind != RelationshipEventKind::CONTACT_ACCEPTED
    {
        return Err(MailboxError::InvalidInput("request acceptance event scope"));
    }
    let accepted =
        decode_canonical_body::<RelationshipContactAccepted>(body.event_body.as_slice())?;
    if accepted.request_id != plan.request
        || accepted.peer_account != plan.peer
        || accepted.requested_event_id != plan.node
        || !body.causal_parents.as_slice().contains(&plan.node)
    {
        return Err(MailboxError::InvalidInput(
            "request acceptance node binding",
        ));
    }
    crate::account_view::prepared_cas::check_in_write(tx, &plan.evidence)
        .map_err(|_| MailboxError::StateChanged)
}
pub(crate) fn apply_request_acceptance_in_write(
    tx: &redb::WriteTransaction,
    plan: &PreparedRequestAcceptance,
) -> MailboxResult<()> {
    apply_ticket_in_write(tx, &plan.ticket)
}
