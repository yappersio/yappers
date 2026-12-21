//! Opaque, canonical text codec for a scoped join link (ADR 0055 plan slice
//! S25b1, owner decision 23; 6e E1): the room, the join link's record and its
//! key, and a device's own endpoint, shareable so a non-member can dial in
//! and ask to join. Structured exactly like
//! [`crate::scoped_invite_link::ScopedInviteLink`] gives `ScopedInviteTicket`
//! its own text form -- an ASCII, prefixed, single-token string carrying its
//! own version and checksum that either parses back to the exact value that
//! was encoded or fails closed -- but under its own distinct prefix, so a
//! join link and an invite link can never be confused for one another.
//!
//! **This link carries a secret** (6e E1): the seed of the join link's own
//! key, whose public half the link's `JOIN_LINK_CREATED` record names. A
//! requester proves it holds the key by signing the session it dials
//! (`hub_core::room_join_link::RoomJoinLinkPossession`), and the device it
//! dials admits it only while the record lets the link admit -- unrevoked,
//! unexpired, a use left. The seed never enters a record or a log: buffers
//! holding it are zeroizing, and `Debug` shows the key's public half only.
//!
//! The text itself -- its layout, version, checksum and bounds -- is
//! [`hub_core::scoped_link::JoinLinkParts`]; this module adds what needs a key
//! or the network's address types.
//!
//! What this module deliberately does **not** do: resolve a live address,
//! decide whether a Space currently lets a link admit, or dial anything.
//! Building a link from a running account and acting on one once parsed are
//! `scoped_room::join_link`'s and `scoped_room::join`'s jobs; this module is
//! only ever the text codec in between.

use hub_core::{
    ids::{RoomId, RoomOperationId},
    scoped_link::{JoinLinkParts, ScopedJoinLinkError, encode_join_link},
    scoped_link_extension::ScopedLinkExtension,
};
use hub_crypto::RoomJoinLinkKey;

use crate::{scoped_link_display_hint::ScopedLinkDisplayHint, scoped_room::ScopedEndpointHint};

/// Shareable scoped-join locator (6e E1): the room a non-member should dial
/// into, the join link it asks through and that link's key, and the device to
/// dial -- by its full address (ADR 0055 plan slice S17b) -- with the name
/// that device gave the Space, when it signed one (test round 1, T8).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedJoinLink {
    room_id: RoomId,
    link_operation_id: RoomOperationId,
    link_key: RoomJoinLinkKey,
    issuer_endpoint_hint: ScopedEndpointHint,
    display_hint: Option<ScopedLinkDisplayHint>,
    extensions: ScopedLinkExtension,
}

impl ScopedJoinLink {
    /// A link carrying no display hint; see [`Self::with_display_hint`].
    #[must_use]
    pub fn new(
        room_id: RoomId,
        link_operation_id: RoomOperationId,
        link_key: RoomJoinLinkKey,
        issuer_endpoint_hint: ScopedEndpointHint,
    ) -> Self {
        Self {
            room_id,
            link_operation_id,
            link_key,
            issuer_endpoint_hint,
            display_hint: None,
            extensions: ScopedLinkExtension::default(),
        }
    }

    /// This link carrying `display_hint` (test round 1, T8), which must be
    /// signed for its room by the key of the endpoint it names
    /// ([`ScopedJoinLinkError::InvalidDisplayHint`] otherwise); `None`
    /// carries none.
    pub fn with_display_hint(
        mut self,
        display_hint: Option<ScopedLinkDisplayHint>,
    ) -> Result<Self, ScopedJoinLinkError> {
        let endpoint_id = self.issuer_endpoint_hint.iroh_endpoint_id();
        if let Some(hint) = &display_hint
            && !hint.verifies(self.room_id, endpoint_id)
        {
            return Err(ScopedJoinLinkError::InvalidDisplayHint);
        }
        self.display_hint = display_hint;
        Ok(self)
    }

    /// Parses a string previously produced by [`Self::into_text`].
    pub fn parse(input: &str) -> Result<Self, ScopedJoinLinkError> {
        let parts = JoinLinkParts::parse(input)?;
        let issuer_endpoint_hint = ScopedEndpointHint::from_wire(parts.endpoint_hint)
            .map_err(|_| ScopedJoinLinkError::InvalidEndpointHint)?;
        let endpoint_id = issuer_endpoint_hint.iroh_endpoint_id();
        let display_hint = parts
            .display_hint
            .map(|hint| {
                ScopedLinkDisplayHint::verified(hint, parts.room_id, endpoint_id)
                    .ok_or(ScopedJoinLinkError::InvalidDisplayHint)
            })
            .transpose()?;
        Ok(Self {
            room_id: parts.room_id,
            link_operation_id: parts.link_operation_id,
            link_key: RoomJoinLinkKey::from_seed(parts.link_key_seed),
            issuer_endpoint_hint,
            display_hint,
            extensions: parts.extensions,
        })
    }

    pub fn into_text(self) -> Result<String, ScopedJoinLinkError> {
        encode_join_link(
            self.room_id,
            self.link_operation_id,
            &self.link_key.seed(),
            self.issuer_endpoint_hint.wire(),
            self.display_hint.as_ref().map(ScopedLinkDisplayHint::wire),
            &self.extensions,
        )
    }

    #[must_use]
    pub const fn room_id(&self) -> RoomId {
        self.room_id
    }

    /// The join link's `JOIN_LINK_CREATED` operation id.
    #[must_use]
    pub const fn link_operation_id(&self) -> RoomOperationId {
        self.link_operation_id
    }

    /// The join link's key, which proves possession of the link.
    #[must_use]
    pub const fn link_key(&self) -> &RoomJoinLinkKey {
        &self.link_key
    }

    /// The link device's dialable address (ADR 0055 plan slice S17b).
    #[must_use]
    pub const fn issuer_endpoint_hint(&self) -> &ScopedEndpointHint {
        &self.issuer_endpoint_hint
    }

    /// The Space name the link device signed into this link, if any (test
    /// round 1, T8).
    #[must_use]
    pub const fn display_hint(&self) -> Option<&ScopedLinkDisplayHint> {
        self.display_hint.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use hub_core::scoped_link::{SCOPED_JOIN_LINK_PREFIX, SCOPED_JOIN_LINK_VISIBLE_CHARS};
    use hub_net::IrohEndpointAddr;
    use zeroize::Zeroizing;

    use super::*;

    fn link_endpoint_secret() -> iroh::SecretKey {
        iroh::SecretKey::from_bytes(&[0x22; 32])
    }

    fn link_endpoint_id() -> iroh::EndpointId {
        link_endpoint_secret().public()
    }

    fn signed_name(secret: &iroh::SecretKey, name: &str) -> ScopedLinkDisplayHint {
        let name = hub_core::room::RoomName::new(name.to_owned()).expect("a Space name");
        ScopedLinkDisplayHint::sign(secret, sample_link().room_id(), name).expect("a named hint")
    }

    fn link_key() -> RoomJoinLinkKey {
        RoomJoinLinkKey::from_seed(Zeroizing::new([0x44; 32]))
    }

    fn sample_link() -> ScopedJoinLink {
        let address = IrohEndpointAddr::new(link_endpoint_id())
            .with_ip_addr("192.168.1.20:4433".parse().unwrap())
            .with_relay_url("https://relay.example".parse().unwrap());
        ScopedJoinLink::new(
            RoomId::from_bytes([0x11; 32]),
            RoomOperationId::from_bytes([0x33; 32]),
            link_key(),
            ScopedEndpointHint::from_endpoint_addr(&address).expect("a dialable hint"),
        )
    }

    /// PRIV-2: a join link handed to a stranger names the issuer's relay and
    /// no IP address, public or LAN.
    #[test]
    fn a_join_link_carries_no_ip_address() {
        let address = IrohEndpointAddr::new(link_endpoint_id())
            .with_ip_addr("203.0.113.7:4433".parse().unwrap())
            .with_ip_addr("192.168.1.20:4433".parse().unwrap())
            .with_relay_url("https://relay.example".parse().unwrap());
        let link = ScopedJoinLink::new(
            RoomId::from_bytes([0x11; 32]),
            RoomOperationId::from_bytes([0x33; 32]),
            link_key(),
            ScopedEndpointHint::from_endpoint_addr(&address).expect("a dialable hint"),
        );
        let parsed =
            ScopedJoinLink::parse(&link.into_text().expect("encode text")).expect("parse text");
        assert!(parsed.issuer_endpoint_hint().direct_addresses().is_empty());
        assert_eq!(parsed.issuer_endpoint_hint().relay_urls().len(), 1);
        assert_eq!(
            parsed
                .issuer_endpoint_hint()
                .endpoint_addr()
                .unwrap()
                .ip_addrs()
                .count(),
            0
        );
    }

    #[test]
    fn link_round_trips_through_text_with_its_key() {
        let link = sample_link();
        let encoded = link.clone().into_text().expect("encode text");
        assert!(encoded.starts_with(SCOPED_JOIN_LINK_PREFIX));

        let parsed = ScopedJoinLink::parse(&encoded).expect("parse text");
        assert_eq!(parsed, link);
        assert_eq!(parsed.room_id(), link.room_id());
        assert_eq!(parsed.link_operation_id(), link.link_operation_id());
        assert_eq!(parsed.link_key().public_key(), link_key().public_key());
        assert_eq!(parsed.issuer_endpoint_hint(), link.issuer_endpoint_hint());
        assert_eq!(parsed.display_hint(), None);
        // The seed shows in no log line.
        assert!(!format!("{parsed:?}").contains("68, 68, 68"));
        assert!(!format!("{parsed:?}").contains("44, 44, 44"));
    }

    /// Test round 1, T8: the signed Space name travels with the link and
    /// parses back; a name the link's endpoint key did not sign is refused.
    #[test]
    fn display_hint_round_trips_and_must_be_signed_by_the_links_endpoint() {
        let hint = signed_name(&link_endpoint_secret(), "Book club");
        let link = sample_link()
            .with_display_hint(Some(hint.clone()))
            .expect("the link's own key signed it");
        let encoded = link.clone().into_text().expect("encode text");
        let parsed = ScopedJoinLink::parse(&encoded).expect("parse text");
        assert_eq!(parsed, link);
        assert_eq!(parsed.display_hint(), Some(&hint));
        assert_eq!(hint.space_name(), "Book club");

        let stranger = iroh::SecretKey::from_bytes(&[0x33; 32]);
        assert_eq!(
            sample_link().with_display_hint(Some(signed_name(&stranger, "Book club"))),
            Err(ScopedJoinLinkError::InvalidDisplayHint)
        );

        // Another key's name, behind a valid checksum.
        let mut parts = JoinLinkParts::parse(&encoded).expect("the link's parts");
        parts.display_hint = Some(signed_name(&stranger, "Book club").wire().clone());
        assert_eq!(
            ScopedJoinLink::parse(&parts.encode().expect("encode the parts")),
            Err(ScopedJoinLinkError::InvalidDisplayHint)
        );
    }

    #[test]
    fn a_link_with_the_longest_name_stays_within_its_bound() {
        let longest_name = "n".repeat(hub_core::limits::ROOM_NAME_BYTES);
        let encoded = sample_link()
            .with_display_hint(Some(signed_name(&link_endpoint_secret(), &longest_name)))
            .and_then(ScopedJoinLink::into_text)
            .expect("encode text");
        assert!(encoded.len() < SCOPED_JOIN_LINK_VISIBLE_CHARS);
    }
}
