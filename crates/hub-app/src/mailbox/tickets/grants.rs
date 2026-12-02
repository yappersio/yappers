//! Outgoing requests and accepted-contact refresh prepare root-free reply grants.
//! Existing policies/extensions remain exact; only absent grants use spec defaults.
use super::*;
use hub_core::mailbox::{
    grants::{Grant, GrantKind, GrantState},
    provisioning::Plan,
};
use hub_crypto::mailbox::MailboxSecret;
use hub_store::mailbox::control::{OwnGrantChange, OwnGrantPolicy};

/// US-02: how many contact grants it takes to fill a store's allocation: a new contact grant
/// gets at most this share of the plan's items and bytes.
pub(crate) const CONTACT_GRANT_SHARE: u64 = 8;
/// The most items and bytes a new contact grant ever gets, whatever the plan.
const CONTACT_GRANT_MAX_ITEMS: u64 = 2_500;
const CONTACT_GRANT_MAX_BYTES: u64 = 4 * 1024 * 1024;

/// US-02: the items and bytes a new contact grant gets in a store under `plan`: an eighth of the
/// allocation (1,250 items and 2 MiB of the default 10,000 and 16 MiB), so filling it while every
/// device of the account is offline takes eight or more contacts. A sender past its grant's share
/// keeps the mail in its outbox until a device fetches; none is lost. `None` when the share does
/// not fit a grant's fields.
/// Wake budget a contact grant asks for (owner 2026-11-23: a reasonable level, not a tight cap):
/// a friend can wake this device for up to 300 messages and 100 calls an hour; past that the
/// copies still arrive, only extra wakes are skipped. The gateway's own buckets stay the ceiling.
pub(crate) const CONTACT_MESSAGE_WAKES_PER_HOUR: u16 = 300;
pub(crate) const CONTACT_CALL_WAKES_PER_HOUR: u16 = 100;

pub(crate) fn contact_grant_share(plan: &Plan) -> Option<(u16, u32)> {
    let items = (u64::from(plan.max_items) / CONTACT_GRANT_SHARE).min(CONTACT_GRANT_MAX_ITEMS);
    let bytes = (plan.max_bytes / CONTACT_GRANT_SHARE).min(CONTACT_GRANT_MAX_BYTES);
    Some((u16::try_from(items).ok()?, u32::try_from(bytes).ok()?))
}

/// Prepares durable reply authorization for the current own request stores.
/// Only an explicit request action may reactivate a revoked grant.
/// No root key, network operation or received ticket is used.
///
/// Grant follows friendship (lifetime caps audit 2026-11-29, L12): an automatic refresh
/// (`allow_reactivate == false`) creates a grant only for a peer the settled account view
/// lists as an accepted or pending contact and whose relationship is not retired. A peer with
/// no view row is refused too: once a store applies a revocation the ledger keeps no row, so a
/// former friend whose retirement left the view, or a restored device's peer, looks exactly
/// like an unrelated account. An existing active grant is kept; a peer whose view row ends
/// loses it on every device (`revoke_grants_of_ended_peer`). A revoked grant's row leaves the ledger once its store applies the
/// revocation, so this, not the row, is what keeps a refresh from re-granting a former friend.
pub fn prepare_reply_grants(
    allow_reactivate: bool,
    store: &hub_store::Store,
    account: AccountId,
    peer: AccountId,
    device: &DeviceKeyBundle,
    pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
) -> Result<Vec<StoreId>, TicketIssueError> {
    if account == peer
        || store
            .account_block(account, peer)
            .map_err(hub_store::mailbox::MailboxError::from)?
            .is_some()
    {
        return Err(hub_store::mailbox::MailboxError::InvalidInput(
            "reply grant peer is blocked or local",
        )
        .into());
    }
    let discovery = own_discovery(store, account, "", pins)?;
    let sources = discovery
        .mailbox()?
        .bootstrap
        .decode()?
        .entries
        .as_slice()
        .iter()
        .map(|entry| entry.decode().map(|entry| entry.store_id))
        .collect::<Result<Vec<_>, _>>()?;
    let mut granted = Vec::with_capacity(sources.len());
    for source in &sources {
        let current = store
            .mailbox()
            .current_control_image(account)?
            .ok_or(hub_store::mailbox::MailboxError::PendingAuthority)?;
        let control = store
            .mailbox()
            .store_control(account, *source)?
            .ok_or(hub_store::mailbox::MailboxError::PendingAuthority)?;
        let roster = control.roster.decode()?;
        let secret = MailboxSecret::from_bytes(current.row().mrs.into());
        let id = secret.grant_id(*source, roster.allocation, peer)?;
        let previous =
            store
                .mailbox()
                .own_grant_decision(account, *source, GrantKind::WRITE, id)?;
        let policy = if let Some(previous) = previous {
            let update = previous.decode()?;
            let grant = hub_core::codec::decode_canonical_body::<Grant>(update.payload.as_slice())?;
            if grant.state == GrantState::ACTIVE {
                store
                    .mailbox()
                    .owned_contact_ticket(account, peer, *source)?;
                granted.push(*source);
                continue;
            }
            if grant.state != GrantState::REVOKED {
                return Err(
                    CanonicalWireError::Unknown(hub_core::codec::UnknownPart::Kind(
                        grant.state.code(),
                    ))
                    .into(),
                );
            }
            if !allow_reactivate {
                return Err(hub_store::mailbox::MailboxError::InvalidInput(
                    "reply grant is revoked",
                )
                .into());
            }
            OwnGrantPolicy {
                max_items: grant.max_items,
                max_bytes: grant.max_bytes,
                message_wakes_per_hour: grant.message_wakes_per_hour,
                call_wakes_per_hour: grant.call_wakes_per_hour,
            }
        } else {
            if !allow_reactivate && !live_contact(store, account, peer)? {
                return Err(hub_store::mailbox::MailboxError::InvalidInput(
                    "reply grant peer is not a live contact",
                )
                .into());
            }
            // A full plan takes no new grant: the store would refuse it and stall every later
            // grant's replay. The contact keeps the other store, live delivery and its outbox.
            if store.mailbox().own_grants_full(account, *source)? {
                tracing::warn!(
                    store = ?source,
                    "mailbox: the store's plan holds its most contact grants; no grant added"
                );
                continue;
            }
            let (max_items, max_bytes) =
                contact_grant_share(&roster.plan.decode()?).ok_or(TicketIssueError::Bound)?;
            OwnGrantPolicy {
                max_items,
                max_bytes,
                message_wakes_per_hour: CONTACT_MESSAGE_WAKES_PER_HOUR,
                call_wakes_per_hour: CONTACT_CALL_WAKES_PER_HOUR,
            }
        };
        store.mailbox().prepare_own_grant(
            device,
            account,
            peer,
            *source,
            if allow_reactivate {
                OwnGrantChange::Activate(policy)
            } else {
                OwnGrantChange::EnsureActive(policy)
            },
        )?;
        granted.push(*source);
    }
    if granted.is_empty() && !sources.is_empty() {
        return Err(TicketIssueError::GrantsFull);
    }
    Ok(granted)
}

/// Whether an automatic refresh may create a grant for `peer`: its relationship is not
/// retired and the settled account view lists it as an accepted or pending contact. A view
/// that is not settled yet is a transient refusal, retried with the next refresh.
pub(crate) fn live_contact(
    store: &hub_store::Store,
    account: AccountId,
    peer: AccountId,
) -> Result<bool, TicketIssueError> {
    if store
        .relationships()
        .peer_is_retired(account, peer)
        .map_err(hub_store::mailbox::MailboxError::from)?
    {
        return Ok(false);
    }
    let view = store
        .account_views()
        .current_view(account)
        .map_err(|_| hub_store::mailbox::MailboxError::PendingAuthority)?
        .ok_or(hub_store::mailbox::MailboxError::PendingAuthority)?;
    Ok(view.contact(peer).is_some_and(|contact| {
        matches!(
            contact.state,
            hub_core::wire::ContactState::ACCEPTED | hub_core::wire::ContactState::PENDING
        )
    }))
}

/// Whether `account` holds an ACTIVE contact WRITE grant for `peer` at `source`.
pub(crate) fn holds_active_grant(
    store: &hub_store::Store,
    account: AccountId,
    peer: AccountId,
    source: StoreId,
) -> Result<bool, TicketIssueError> {
    let Some(current) = store.mailbox().current_control_image(account)? else {
        return Ok(false);
    };
    let Some(control) = store.mailbox().store_control(account, source)? else {
        return Ok(false);
    };
    let secret = MailboxSecret::from_bytes(current.row().mrs.into());
    let id = secret.grant_id(source, control.roster.decode()?.allocation, peer)?;
    let Some(decision) =
        store
            .mailbox()
            .own_grant_decision(account, source, GrantKind::WRITE, id)?
    else {
        return Ok(false);
    };
    let update = decision.decode()?;
    Ok(
        hub_core::codec::decode_canonical_body::<Grant>(update.payload.as_slice())?.state
            == GrantState::ACTIVE,
    )
}

#[cfg(test)]
mod tests;
