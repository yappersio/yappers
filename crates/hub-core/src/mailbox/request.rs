//! Root-pinned first contact and offline reply capability carriers (I15, I21).

use super::authority::AuthorityLocator;
use super::ids::*;
use super::mailbox_body;
use super::ticket::ContactTicket;
use super::ticket::DeviceCertificate;
use crate::codec::CanonicalBytes;
use crate::{
    bounded::{BoundedBytes, BoundedVec},
    codec::CanonicalShapeError,
    ids::{AccountId, DeliveryId},
    wire::Ed25519Signature,
};

crate::wire::open_u16_registry!(
    /// Open mailbox application control carrier.
    ControlKind { TICKET_EXCHANGE = 0 }
);
impl crate::codec::ValidateField for ControlKind {}

crate::wire::open_u16_registry!(
    /// Copy-ID kind in the independently keyed public-request namespace.
    RequestCopyKind { PLAIN = 0 }
);
impl crate::codec::ValidateField for RequestCopyKind {}

mailbox_body! {
    /// Public request entry in a distinct namespace from ordinary grants.
    RequestEntry, max=96, ext=64, {
        /// Already configured mailbox service.
        store_id: StoreId,
        /// MRS-derived request entry ID for this store and request epoch.
        entry_id: [u8; 16],
    }
}
crate::codec::extensions! {
    /// Root approval of a content version distinct from authority-key generation.
    pub struct RequestBootstrapExtensions {
        /// Absent binds the authority version through its KDF generation.
        4 => authority_epoch: u32,
    }
}

mailbox_body! {
    /// Root-signed request keys and authority-access binding.
    RequestBootstrap, max=456, ext=64, ext_type=RequestBootstrapExtensions, {
        /// Request epoch, independent of ordinary allocation encryption epoch.
        epoch: u32,
        /// Root-pinned X25519 request encryption public key.
        request_key: [u8; 32],
        /// Request-copy identity key shared by discovery.
        copy_key: [u8; 32],
        /// Distinct request entries at at most two introduced stores.
        entries: BoundedVec<CanonicalBytes<RequestEntry, 96>, 2>,
        /// Invitation-pool token, intentionally exposed by public sharing.
        invitation_token: [u8; 32],
        /// Root commitment to sealing key and fixed authority read capabilities.
        authority_access_hash: [u8; 32],
        /// Root signature under hub.mailbox.request-bootstrap.v1 and AccountId.
        root_signature: Ed25519Signature,
    }; signature = root_signature; validate = validate_bootstrap
}
fn validate_bootstrap(value: &RequestBootstrap) -> Result<(), CanonicalShapeError> {
    if value.entries.is_empty() {
        return Err(CanonicalShapeError::new("request bootstrap has no entry"));
    }
    let mut stores = std::collections::BTreeSet::new();
    for bytes in value.entries.as_slice() {
        let entry = bytes.decode().map_err(super::validation::child_error)?;
        if !stores.insert(entry.store_id) {
            return Err(CanonicalShapeError::new("duplicate request store"));
        }
    }
    Ok(())
}
impl std::fmt::Debug for RequestBootstrap {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("RequestBootstrap([REDACTED])")
    }
}
mailbox_body! {
    /// Root-bound mailbox discovery, present only for confirmed publication.
    MailboxDiscovery, max=1943, ext=64, {
        /// Root-authenticated request keys and entries.
        bootstrap: CanonicalBytes<RequestBootstrap, 456>,
        /// Latest authority locator covering every request store.
        authority: CanonicalBytes<AuthorityLocator, 1419>,
    }; validate = |value: &MailboxDiscovery| require_latest(&value.authority)
}
crate::codec::extensions! {
    /// Exactly one usable first-contact transport.
    pub struct FriendDiscoveryExtensions {
        /// Confirmed mailbox request and authority capabilities.
        1 => mailbox: MailboxDiscovery,
        /// Signed current direct/relay card; both devices must be online.
        3 => direct_card: BoundedBytes<2048>,
    }
}
mailbox_body! {
    /// Public invitation, with either mailbox access or a signed live route.
    FriendDiscovery, max=2302, ext=2140, ext_type=FriendDiscoveryExtensions, {
        /// Discoverable account identity.
        account_id: AccountId,
        /// Display name as exact UTF-8 bytes, at most 128.
        name: BoundedBytes<128>,
    }; validate = validate_discovery
}
fn validate_discovery(value: &FriendDiscovery) -> Result<(), CanonicalShapeError> {
    if value.ext.mailbox.is_some() == value.ext.direct_card.is_some() {
        return Err(CanonicalShapeError::new("discovery requires one transport"));
    }
    if let Some(mailbox) = &value.ext.mailbox {
        crate::codec::encode_canonical_body(mailbox).map_err(super::validation::child_error)?;
    }
    if let Some(card) = &value.ext.direct_card {
        let card = crate::codec::decode_canonical_body::<crate::hub_card::HubCard>(card.as_slice())
            .map_err(super::validation::child_error)?;
        if card.unsigned.account_id != value.account_id {
            return Err(CanonicalShapeError::new("direct invite account"));
        }
    }
    std::str::from_utf8(value.name.as_slice())
        .map_err(|_| CanonicalShapeError::new("invalid name UTF-8"))?;
    Ok(())
}
impl FriendDiscovery {
    /// Requires confirmed mailbox discovery; direct-only invitations have none.
    pub fn mailbox(&self) -> Result<&MailboxDiscovery, crate::codec::CanonicalWireError> {
        self.ext
            .mailbox
            .as_ref()
            .ok_or_else(|| crate::codec::CanonicalWireError::InvalidShape {
                body_name: "FriendDiscovery",
                error: CanonicalShapeError::new("direct invite has no mailbox credentials"),
            })
    }
}
impl std::fmt::Debug for MailboxDiscovery {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("MailboxDiscovery([REDACTED])")
    }
}
pub(crate) fn require_latest(
    value: &CanonicalBytes<AuthorityLocator, 1419>,
) -> Result<(), CanonicalShapeError> {
    if !value
        .decode()
        .map_err(super::validation::child_error)?
        .is_latest()
    {
        return Err(CanonicalShapeError::new(
            "first contact requires latest authority",
        ));
    }
    Ok(())
}
crate::codec::extensions! {
    /// Request provenance anchor; absent anchors remain decodable but establish no node.
    pub struct RequestPlainExtensions {
        /// Canonical activation anchor for mailbox requests, signed card manifest for direct requests.
        /// It grants no current authority.
        1 => author_manifest_id: [u8;32],
        /// Signup-backed offline request and reply capabilities.
        3 => mailbox: RequestMailbox,
        /// Live author route for first contact without mailbox credentials.
        5 => direct_card: BoundedBytes<2048>,
        /// What the author device held newest of the same sender's earlier request when it
        /// signed this one (rule 2.1). A request node: this one renews it -- one logical request,
        /// so an acceptance of either counts, a closure of either closes both, and only the newest
        /// is pending (a lagging sibling or a resend never voids a friendship). A closure
        /// (withdrawal, or removal of an acceptance) that ended that request: this one starts a
        /// new request after it. Concurrent nodes name none of each other and both stay live.
        /// Critical: it changes the consent verdict.
        7 => supersedes: [u8; 32],
        /// L11: on a renewal (`supersedes` names a request node), the incarnation of the node it
        /// renews: the id of the fresh request node at the root of its chain. Absent on a root
        /// node, which is its own incarnation, so each node has one encoding. The claim is taken
        /// as signed and never checked against the renewed node, held or pruned, so pruned and
        /// unpruned holders agree; a wrong claim harms only its author. Critical: the node's
        /// lanes and its retirement are keyed by it.
        9 => incarnation: [u8; 32],
    }
}
mailbox_body! {
    /// Optional mailbox credentials, absent from direct-only first contact.
    RequestMailbox, max=2793, ext=64, {
        /// Root-certified author device evidence.
        certificate: CanonicalBytes<DeviceCertificate, 262>,
        /// Sender-issued ticket retained pending and installed only on acceptance.
        reply_ticket: CanonicalBytes<ContactTicket, 584>,
        /// Sender's root-authenticated request bootstrap.
        sender_bootstrap: CanonicalBytes<RequestBootstrap, 456>,
        /// Latest source for current membership validation before acceptance.
        authority: CanonicalBytes<AuthorityLocator, 1419>,
    }; validate = |value: &RequestMailbox| require_latest(&value.authority)
}
mailbox_body! {
    /// Signed consent shared by live first contact and mailbox delivery.
    RequestPlain, max=3672, ext=2874, ext_type=RequestPlainExtensions, {
        /// Stable request identity.
        request_id: [u8; 16],
        /// Account author of the first-contact request.
        sender: AccountId,
        /// Exact sender display-name bytes.
        name: BoundedBytes<128>,
        /// Intended recipient account, checked before installation.
        recipient: AccountId,
        /// Exact greeting bytes, at most 512.
        greeting: BoundedBytes<512>,
        /// Signed creation time in Unix milliseconds; request lifetime is 24 hours.
        created_at: u64,
        /// Sender-device signature under hub.mailbox.request.v1 with sender context.
        signature: Ed25519Signature,
    }; signature = signature; validate = validate_request_plain
}
fn validate_request_plain(value: &RequestPlain) -> Result<(), CanonicalShapeError> {
    if value.ext.mailbox.is_some() == value.ext.direct_card.is_some() {
        return Err(CanonicalShapeError::new(
            "request requires one author carrier",
        ));
    }
    if let Some(mailbox) = &value.ext.mailbox {
        crate::codec::encode_canonical_body(mailbox).map_err(super::validation::child_error)?;
    }
    if let Some(card) = &value.ext.direct_card {
        let card = crate::codec::decode_canonical_body::<crate::hub_card::HubCard>(card.as_slice())
            .map_err(super::validation::child_error)?;
        if card.unsigned.account_id != value.sender
            || value
                .ext
                .author_manifest_id
                .is_some_and(|anchor| anchor != card.unsigned.manifest_id.into_bytes())
        {
            return Err(CanonicalShapeError::new("direct request author account"));
        }
    }
    if value.request_id == [0; 16] {
        return Err(CanonicalShapeError::new("zero request identity"));
    }
    if value
        .ext
        .incarnation
        .is_some_and(|incarnation| incarnation == [0; 32])
        || (value.ext.incarnation.is_some() && value.ext.supersedes.is_none())
    {
        return Err(CanonicalShapeError::new(
            "an incarnation is named by a renewal only",
        ));
    }
    std::str::from_utf8(value.name.as_slice())
        .map_err(|_| CanonicalShapeError::new("invalid name UTF-8"))?;
    std::str::from_utf8(value.greeting.as_slice())
        .map_err(|_| CanonicalShapeError::new("invalid greeting UTF-8"))?;
    Ok(())
}

impl RequestPlain {
    /// Retains the requester's signed first-contact access for verification and replies.
    pub fn discovery(&self) -> FriendDiscovery {
        FriendDiscovery {
            account_id: self.sender,
            name: self.name.clone(),
            ext: FriendDiscoveryExtensions {
                mailbox: self.ext.mailbox.as_ref().map(|mailbox| MailboxDiscovery {
                    bootstrap: mailbox.sender_bootstrap.clone(),
                    authority: mailbox.authority.clone(),
                    ext: Default::default(),
                }),
                direct_card: self.ext.direct_card.clone(),
                ..Default::default()
            },
        }
    }
    /// Requires the offline credential carrier; direct-only requests have none.
    pub fn mailbox(&self) -> Result<&RequestMailbox, crate::codec::CanonicalWireError> {
        self.ext
            .mailbox
            .as_ref()
            .ok_or_else(|| crate::codec::CanonicalWireError::InvalidShape {
                body_name: "RequestPlain",
                error: CanonicalShapeError::new("direct request has no mailbox credentials"),
            })
    }
}
impl std::fmt::Debug for RequestMailbox {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("RequestMailbox([REDACTED])")
    }
}

crate::codec::extensions! {
    /// Root-authorized receiving services carried through ordinary ticket exchange.
    pub struct TicketExchangeExtensions {
        /// Root signature binds service keys and authority access for the advertised generation.
        1 => bootstrap: CanonicalBytes<RequestBootstrap, 456>,
    }
}

impl std::fmt::Debug for CanonicalBytes<RequestBootstrap, 456> {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("RequestBootstrap([REDACTED])")
    }
}

mailbox_body! {
    /// Signed ticket exchange usable before a normal friend packet can be built.
    TicketExchange, max=2927, ext=512, ext_type=TicketExchangeExtensions, {
        /// Existing 16-byte delivery identity used for deterministic copy IDs.
        logical_id: DeliveryId,
        /// Issuing account identity.
        sender: AccountId,
        /// Intended receiving account identity.
        recipient: AccountId,
        /// Root-certified issuing device.
        certificate: CanonicalBytes<DeviceCertificate, 262>,
        /// Exact contact capability, including all unknown fields.
        ticket: CanonicalBytes<ContactTicket, 584>,
        /// Latest snapshot for current issuing-device validation.
        authority: CanonicalBytes<AuthorityLocator, 1419>,
        /// Device signature with sender/recipient context under ticket-exchange.v1.
        signature: Ed25519Signature,
    }; signature = signature; validate = |value: &TicketExchange| require_latest(&value.authority)
}
mailbox_body! {
    /// application/yappers.mailbox.control schema 1 open application carrier.
    Control, max=4165, ext=64, {
        /// TicketExchange is kind 0; unknown kinds have no effects.
        kind: ControlKind,
        /// Complete canonical application control body.
        payload: BoundedBytes<4096>,
    }; validate = validate_control
}
impl std::fmt::Debug for CanonicalBytes<TicketExchange, 2927> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("TicketExchange([REDACTED])")
    }
}
fn validate_control(value: &Control) -> Result<(), CanonicalShapeError> {
    if !value.kind.is_known() {
        return Err(CanonicalShapeError::unknown(value.kind.code()));
    }
    crate::codec::decode_canonical_body::<TicketExchange>(value.payload.as_slice())
        .map(|_| ())
        .map_err(super::validation::child_error)
}
