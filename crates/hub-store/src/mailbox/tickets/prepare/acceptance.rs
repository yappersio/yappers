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
    ticket: Option<PreparedTicket>,
    generation: u64,
    authority: [u8; 32],
}
impl PreparedRequestAcceptance {
    /// Whether this exact acceptance activates a mailbox reply capability.
    pub fn has_reply_ticket(&self) -> bool {
        self.ticket.is_some()
    }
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
                            || (matches!(
                                contact.state,
                                ContactState::PENDING | ContactState::IGNORED
                            ) && contact.request_id == Some(request_id)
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
        let ticket = request
            .ext
            .mailbox
            .as_ref()
            .map(|mailbox| {
                self.prepare_checked_ticket(
                    account,
                    mailbox.reply_ticket.clone(),
                    mailbox.authority.clone(),
                    Some(mailbox.certificate.clone()),
                    Some(mailbox.sender_bootstrap.clone()),
                    TicketSource {
                        latest: input.latest,
                        candidate: None,
                        reaccept: true,
                    },
                )
            })
            .transpose()?;
        Ok(PreparedRequestAcceptance {
            account,
            peer,
            request: request_id,
            node,
            evidence,
            ticket,
            generation: self.store.database_generation(),
            authority: input.latest.fingerprint(),
        })
    }
}

pub(crate) fn check_request_acceptance_in_write(
    store: &crate::Store,
    tx: &redb::WriteTransaction,
    plan: &PreparedRequestAcceptance,
    event: &SignedRelationshipEvent,
) -> MailboxResult<()> {
    if store.database_generation() != plan.generation {
        return Err(MailboxError::StateChanged);
    }
    crate::mailbox::control::check_control_authority_in_write(
        tx,
        plan.account,
        plan.peer,
        Some(plan.authority),
    )?;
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
    if let Some(ticket) = &plan.ticket {
        apply_ticket_in_write(tx, ticket)?;
    }
    Ok(())
}
