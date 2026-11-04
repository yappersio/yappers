//! Outgoing requests and accepted-contact refresh prepare root-free reply grants.
//! Existing policies/extensions remain exact; only absent grants use spec defaults.
use super::*;
use hub_core::mailbox::grants::{Grant, GrantKind, GrantState};
use hub_crypto::mailbox::MailboxSecret;
use hub_store::mailbox::control::{OwnGrantChange, OwnGrantPolicy};

/// Prepares durable reply authorization for the current own request stores.
/// Only an explicit request action may reactivate a revoked grant.
/// No root key, network operation or received ticket is used.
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
                return Err(hub_store::mailbox::MailboxError::PendingAuthority.into());
            }
            OwnGrantPolicy {
                max_items: grant.max_items,
                max_bytes: grant.max_bytes,
                message_wakes_per_hour: grant.message_wakes_per_hour,
                call_wakes_per_hour: grant.call_wakes_per_hour,
            }
        } else {
            let plan = roster.plan.decode()?;
            OwnGrantPolicy {
                max_items: u16::try_from(plan.max_items.min(2500))
                    .map_err(|_| TicketIssueError::Bound)?,
                max_bytes: u32::try_from(plan.max_bytes.min(4 * 1024 * 1024))
                    .map_err(|_| TicketIssueError::Bound)?,
                message_wakes_per_hour: 20,
                call_wakes_per_hour: 4,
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
    }
    Ok(sources)
}

#[cfg(test)]
mod tests;
