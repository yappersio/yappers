//! Current discovery codes reuse the existing lookup sealing/registry keys and never fall back to retired parsers.
use hub_core::{
    bounded::BoundedBytes,
    codec::{CanonicalBytes, CanonicalWireError, decode_canonical_body},
    friend_code::{FriendCode, FriendCodeError},
    friend_invite::{FriendInvite, FriendInviteError},
    ids::AccountId,
    mailbox::{ids::StoreId, request::FriendDiscovery},
    wire::Ed25519PublicKey,
};
use hub_crypto::{
    CodeSubject, EntropySource, PermanentCode, ShortCodePublisher, ShortCodeRecords,
    ShortCodeSecret, ShortTicket, ShortTicketKind,
};
#[cfg(test)]
mod tests;

/// Standard current friend lookup expiration, independent of the retained Space lookup implementation.
pub const FRIEND_LOOKUP_LIFETIME_MS: u64 = 24 * 60 * 60 * 1000;
/// Root/service-verified discovery. It does not prove current device membership or friendship.
pub struct VerifiedDiscovery {
    exact: CanonicalBytes<FriendDiscovery, 2302>,
    work_bits: u8,
}
impl VerifiedDiscovery {
    /// Exact canonical discovery including every root-signed child.
    pub fn exact(&self) -> &CanonicalBytes<FriendDiscovery, 2302> {
        &self.exact
    }
    /// Opens the typed current discovery for latest-authority setup or public request sealing.
    pub fn discovery(&self) -> Result<FriendDiscovery, CanonicalWireError> {
        self.exact.decode()
    }
    /// Existing publisher-bound friend-request work metadata from a lookup.
    /// Direct invitations carry no lookup metadata and return zero.
    pub const fn request_work_bits(&self) -> u8 {
        self.work_bits
    }
}
/// A malformed, unsupported, unpinned or incorrectly bound code grants no request permission.
#[derive(Debug, thiserror::Error)]
pub enum CodeError {
    /// Canonical body has malformed or future critical semantics.
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    /// Current direct friend invite parsing failed.
    #[error(transparent)]
    Invite(#[from] FriendInviteError),
    /// Current permanent lookup parsing failed.
    #[error(transparent)]
    Permanent(#[from] FriendCodeError),
    /// Existing publisher-bound lookup sealing failed.
    #[error(transparent)]
    Lookup(#[from] hub_crypto::ShortCodeError),
    /// Root bootstrap or pinned introduction signature failed.
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    /// Local current owner components are unavailable or changed.
    #[error(transparent)]
    Repository(#[from] hub_store::mailbox::MailboxError),
    /// Lookup family, caller identity or current 24-hour expiration is incorrect.
    #[error("friend discovery lookup binding is invalid")]
    Binding,
}
/// Verifies exact current discovery before any authority-route network work is considered.
pub fn verify_discovery(
    local: AccountId,
    exact: CanonicalBytes<FriendDiscovery, 2302>,
    pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
) -> Result<VerifiedDiscovery, CodeError> {
    let value = exact.decode()?;
    if value.account_id == local {
        return Err(CodeError::Binding);
    }
    if let Some(card) = &value.ext.direct_card {
        let card = decode_canonical_body::<hub_core::hub_card::HubCard>(card.as_slice())?;
        hub_crypto::verify_hub_card_signature(&card)?;
    } else {
        hub_crypto::mailbox::verify_bootstrap_access(
            value.account_id,
            &value.mailbox()?.bootstrap.decode()?,
            &value.mailbox()?.authority.decode()?,
            pins,
        )?;
    }
    Ok(VerifiedDiscovery {
        exact,
        work_bits: 0,
    })
}
/// Parses only hubfriend1 current family, preserving Unsupported for feature-local handling.
pub fn parse_invite(
    local: AccountId,
    text: &str,
    pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
) -> Result<VerifiedDiscovery, CodeError> {
    let invite = FriendInvite::parse(text)?;
    verify_discovery(
        local,
        CanonicalBytes::from_bytes(invite.discovery_bytes().to_vec())?,
        pins,
    )
}
/// Produces current discovery from independently converged components only when their root binding matches.
pub fn own_discovery(
    store: &hub_store::Store,
    account: AccountId,
    name: &str,
    pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
) -> Result<FriendDiscovery, CodeError> {
    let current = store
        .mailbox()
        .current_control_image(account)?
        .ok_or(hub_store::mailbox::MailboxError::PendingAuthority)?;
    if !current.row().discovery_ready {
        return Err(hub_store::mailbox::MailboxError::PendingAuthority.into());
    }
    let mut authority = current.row().own_authority.decode()?;
    authority.manifest_id = [0; 32];
    authority.revision = 0;
    authority.plaintext_hash = [0; 32];
    authority.routes = hub_core::bounded::BoundedVec::new(
        authority
            .routes
            .as_slice()
            .iter()
            .map(|value| {
                let mut route = value.decode()?;
                route.record_id = [0; 32];
                CanonicalBytes::from_value(&route)
            })
            .collect::<Result<Vec<_>, CanonicalWireError>>()?,
    )
    .map_err(|_| CodeError::Binding)?;
    let bootstrap = current.row().root_bootstrap.clone();
    hub_crypto::mailbox::verify_bootstrap_access(account, &bootstrap.decode()?, &authority, pins)?;
    Ok(FriendDiscovery {
        account_id: account,
        name: BoundedBytes::new(name.as_bytes().to_vec()).map_err(|_| CodeError::Binding)?,
        ext: hub_core::mailbox::request::FriendDiscoveryExtensions {
            mailbox: Some(hub_core::mailbox::request::MailboxDiscovery {
                bootstrap,
                authority: CanonicalBytes::from_value(&authority)?,
                ext: Default::default(),
            }),
            ..Default::default()
        },
    })
}
const fn lookup(code: &FriendCode) -> PermanentCode {
    PermanentCode::from_fingerprint(*code.fingerprint())
}
fn ticket<'a>(
    value: &'a CanonicalBytes<FriendDiscovery, 2302>,
    expiry: Option<u64>,
) -> ShortTicket<'a> {
    ShortTicket {
        kind: ShortTicketKind::FriendInvite,
        ticket: value.as_bytes(),
        label: None,
        expires_at_ms: expiry,
        friend_request_work_bits: 0,
    }
}
/// Seals exact discovery under the lookup code `code`, which `publisher` and `secret` make,
/// as of `now`: the ticket expires `hub_crypto::LOOKUP_TICKET_LIFETIME_MS` on.
pub fn seal_permanent(
    code: &FriendCode,
    secret: &ShortCodeSecret,
    publisher: &ShortCodePublisher,
    discovery: &FriendDiscovery,
    now: u64,
    entropy: &mut impl EntropySource,
) -> Result<Vec<Vec<u8>>, CodeError> {
    let exact = CanonicalBytes::from_value(discovery)?;
    let expiry = now.saturating_add(hub_crypto::LOOKUP_TICKET_LIFETIME_MS);
    Ok(hub_crypto::seal_permanent_ticket(
        &lookup(code),
        secret,
        publisher,
        CodeSubject::Account(discovery.account_id),
        &ticket(&exact, Some(expiry)),
        now,
        entropy,
    )?)
}
/// Opens only a current canonical discovery payload after the existing publisher-bound lookup check.
pub fn open_permanent(
    local: AccountId,
    text: &str,
    chunks: &[Vec<u8>],
    now: u64,
    pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
) -> Result<VerifiedDiscovery, CodeError> {
    let code = FriendCode::parse(text)?;
    let opened = hub_crypto::open_permanent_ticket(&lookup(&code), chunks, now)?;
    opened_discovery(local, opened, pins)
}
/// Uses the retained short-code cryptography with the current friend's exact one-day expiration policy.
pub fn seal_short(
    code: &ShortCodeRecords,
    secret: &ShortCodeSecret,
    publisher: &ShortCodePublisher,
    discovery: &FriendDiscovery,
    now: u64,
    expiry: u64,
    entropy: &mut impl EntropySource,
) -> Result<Vec<Vec<u8>>, CodeError> {
    if expiry <= now || expiry > now.saturating_add(FRIEND_LOOKUP_LIFETIME_MS) {
        return Err(CodeError::Binding);
    }
    let exact = CanonicalBytes::from_value(discovery)?;
    Ok(hub_crypto::seal_short_ticket(
        code,
        secret,
        publisher,
        CodeSubject::Account(discovery.account_id),
        &ticket(&exact, Some(expiry)),
        entropy,
    )?)
}
/// Resolves current discovery with the 24-hour friend lifetime.
pub fn open_short(
    local: AccountId,
    code: &ShortCodeRecords,
    chunks: &[Vec<u8>],
    now: u64,
    pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
) -> Result<VerifiedDiscovery, CodeError> {
    let opened = hub_crypto::open_short_ticket(code, chunks, now)?;
    if opened.expires_at_ms.is_none_or(|expiry| {
        expiry
            > now
                .saturating_add(FRIEND_LOOKUP_LIFETIME_MS)
                .saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS)
    }) {
        return Err(CodeError::Binding);
    }
    opened_discovery(local, opened, pins)
}
fn opened_discovery(
    local: AccountId,
    opened: hub_crypto::OpenedShortTicket,
    pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
) -> Result<VerifiedDiscovery, CodeError> {
    if opened.kind != ShortTicketKind::FriendInvite {
        return Err(CodeError::Binding);
    }
    let discovery: FriendDiscovery = decode_canonical_body(&opened.ticket)?;
    if opened.subject != CodeSubject::Account(discovery.account_id) {
        return Err(CodeError::Binding);
    }
    let mut verified = verify_discovery(local, CanonicalBytes::from_bytes(opened.ticket)?, pins)?;
    verified.work_bits = opened.friend_request_work_bits;
    Ok(verified)
}
/// Derives a registry record key from the lookup code.
pub fn permanent_record_seed(code: &FriendCode, index: u8) -> zeroize::Zeroizing<[u8; 32]> {
    lookup(code).record_seed(index)
}
