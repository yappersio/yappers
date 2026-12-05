//! Root-free current-device ticket and request composition uses the existing owner ledger and certificate.
use super::codes::{CodeError, own_discovery};
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBytes, CanonicalWireError},
    ids::{AccountId, DeliveryId},
    mailbox::{
        ids::StoreId,
        request::{RequestPlain, TicketExchange},
        ticket::{ContactTicket, DeviceCertificate},
    },
    wire::{Ed25519PublicKey, Ed25519Signature},
};
use hub_crypto::DeviceKeyBundle;
mod grants;
pub use grants::prepare_reply_grants;
pub(crate) use grants::{
    CONTACT_CALL_WAKES_PER_HOUR, CONTACT_MESSAGE_WAKES_PER_HOUR, contact_grant_share,
    holds_active_grant,
};
mod exchange;
pub(crate) use exchange::stage_exchange_draft;
#[cfg(test)]
mod tests;

/// Current composition failures preserve every existing signed control image and never fall back to public PUT.
#[derive(Debug, thiserror::Error)]
pub enum TicketIssueError {
    /// Required own grant, synchronized key or current authority is unavailable.
    #[error(transparent)]
    Repository(#[from] hub_store::mailbox::MailboxError),
    /// Exact bounded signed body failed canonical validation.
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    /// Device identity, root certificate or signing operation failed.
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    /// Current independently converged discovery is not ready.
    #[error(transparent)]
    Discovery(#[from] CodeError),
    /// At most two named stores or a display/greeting bound was exceeded.
    #[error("ticket or request composition bound is invalid")]
    Bound,
    /// Every own mailbox store's plan holds its most active grants: this contact gets no
    /// offline reply grant there, and the store is never sent one it would refuse.
    #[error("every own mailbox store holds its most contact grants")]
    GrantsFull,
}
/// Signs an exact capability under the current device, with no root key or online root device.
pub fn issue_contact_ticket(
    store: &hub_store::Store,
    account: AccountId,
    peer: AccountId,
    device: &DeviceKeyBundle,
    certificate: &DeviceCertificate,
    stores: &[StoreId],
) -> Result<ContactTicket, TicketIssueError> {
    if !(1..=2).contains(&stores.len())
        || stores
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            != stores.len()
    {
        return Err(TicketIssueError::Bound);
    }
    let witness = store
        .mailbox()
        .control_authority_snapshot(
            account,
            account,
            certificate.device_id,
            certificate.device_generation,
        )?
        .ok_or(hub_store::mailbox::MailboxError::PendingAuthority)?;
    if witness.known_revoked()
        || !witness.active()
        || certificate.device_id != device.device_id()
        || certificate.device_generation != device.generation()
    {
        return Err(hub_store::mailbox::MailboxError::PendingAuthority.into());
    }
    let active = witness
        .current_device()
        .ok_or(hub_store::mailbox::MailboxError::PendingAuthority)?;
    if active.signing_public_key.as_bytes() != &certificate.signing_key
        || active.encryption_public_key.as_bytes() != &certificate.encryption_key
    {
        return Err(hub_store::mailbox::MailboxError::PendingAuthority.into());
    }
    hub_crypto::mailbox::verify_certificate(account, certificate)?;
    let mut capabilities = Vec::new();
    for service in stores {
        match store
            .mailbox()
            .owned_contact_ticket(account, peer, *service)
        {
            Ok(ticket) => capabilities.push(CanonicalBytes::from_value(&ticket)?),
            // A store whose plan is full holds no grant for this contact: the ticket names the
            // other store alone.
            Err(hub_store::mailbox::MailboxError::PendingAuthority)
                if store.mailbox().own_grants_full(account, *service)? => {}
            Err(error) => return Err(error.into()),
        }
    }
    if capabilities.is_empty() {
        return Err(TicketIssueError::GrantsFull);
    }
    Ok(device.sign_mailbox_ticket(
        account,
        peer,
        ContactTicket {
            stores: BoundedVec::new(capabilities).map_err(|_| TicketIssueError::Bound)?,
            issuer_device: device.device_id(),
            issuer_generation: device.generation(),
            signature: Ed25519Signature::from_bytes([0; 64]),
            ext: hub_core::mailbox::ticket::ContactTicketExtensions {
                provider_revision: Some(
                    store
                        .mailbox()
                        .current_control_image(account)?
                        .ok_or(hub_store::mailbox::MailboxError::PendingAuthority)?
                        .row()
                        .authority_epoch,
                ),
                ..Default::default()
            },
        },
    )?)
}
/// Frozen local UI values used to compose one signed first-contact request.
pub struct RequestDraft<'a> {
    /// Stable request identity selected once by the existing friend-request owner.
    pub request_id: [u8; 16],
    /// Intended receiving account, never inferred from an endpoint.
    pub recipient: AccountId,
    /// Local display name, at most 128 UTF-8 bytes.
    pub name: &'a str,
    /// Initial greeting, at most 512 UTF-8 bytes.
    pub greeting: &'a str,
    /// Corrected signed original creation time; retries retain it exactly.
    pub created_at: u64,
}
/// Composes the complete signed request with an offline reply ticket already backed by own active grants.
pub fn compose_request(
    store: &hub_store::Store,
    account: AccountId,
    device: &DeviceKeyBundle,
    certificate: &DeviceCertificate,
    draft: RequestDraft<'_>,
    pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
) -> Result<RequestPlain, TicketIssueError> {
    let anchor = store
        .mailbox()
        .canonical_request_anchor(account, certificate)?;
    let discovery = own_discovery(store, account, draft.name, pins)?;
    let stores = discovery
        .mailbox()?
        .bootstrap
        .decode()?
        .entries
        .as_slice()
        .iter()
        .map(|entry| entry.decode().map(|v| v.store_id))
        .collect::<Result<Vec<_>, _>>()?;
    let ticket = issue_contact_ticket(
        store,
        account,
        draft.recipient,
        device,
        certificate,
        &stores,
    )?;
    let link = store
        .relationships()
        .request_chain_link(account, draft.recipient)
        .map_err(hub_store::mailbox::MailboxError::from)?;
    Ok(device.sign_mailbox_request(RequestPlain {
        request_id: draft.request_id,
        sender: account,
        name: discovery.name.clone(),
        recipient: draft.recipient,
        greeting: BoundedBytes::new(draft.greeting.as_bytes().to_vec())
            .map_err(|_| TicketIssueError::Bound)?,
        created_at: draft.created_at,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: hub_core::mailbox::request::RequestPlainExtensions {
            mailbox: Some(hub_core::mailbox::request::RequestMailbox {
                certificate: CanonicalBytes::from_value(certificate)?,
                reply_ticket: CanonicalBytes::from_value(&ticket)?,
                sender_bootstrap: discovery.mailbox()?.bootstrap.clone(),
                authority: discovery.mailbox()?.authority.clone(),
                ext: Default::default(),
            }),
            author_manifest_id: Some(anchor.into_bytes()),
            supersedes: link.supersedes,
            incarnation: link.incarnation,
            ..Default::default()
        },
    })?)
}
/// Produces the current ticket exchange control used before ordinary offline reply composition.
pub fn compose_exchange(
    store: &hub_store::Store,
    account: AccountId,
    recipient: AccountId,
    logical: DeliveryId,
    device: &DeviceKeyBundle,
    certificate: &DeviceCertificate,
    pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
) -> Result<TicketExchange, TicketIssueError> {
    let discovery = own_discovery(store, account, "", pins)?;
    let stores = discovery
        .mailbox()?
        .bootstrap
        .decode()?
        .entries
        .as_slice()
        .iter()
        .map(|entry| entry.decode().map(|v| v.store_id))
        .collect::<Result<Vec<_>, _>>()?;
    let ticket = issue_contact_ticket(store, account, recipient, device, certificate, &stores)?;
    Ok(device.sign_mailbox_ticket_exchange(TicketExchange {
        logical_id: logical,
        sender: account,
        recipient,
        certificate: CanonicalBytes::from_value(certificate)?,
        ticket: CanonicalBytes::from_value(&ticket)?,
        authority: discovery.mailbox()?.authority.clone(),
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: hub_core::mailbox::request::TicketExchangeExtensions {
            bootstrap: Some(discovery.mailbox()?.bootstrap.clone()),
            ..Default::default()
        },
    })?)
}
