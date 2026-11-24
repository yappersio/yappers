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
//! Layout, before `BASE64URL_NOPAD` (version 5): a version byte, `room_id`,
//! the link's creation operation id and the link key's seed (fixed width),
//! the link device's [`ScopedEndpointHint`] in that type's own encoding --
//! its endpoint id plus the relay URLs it can be dialed at (ADR 0055 plan
//! slice S17b; a stranger-facing hint carries no IP address, PRIV-2) -- then
//! the optional Space-name display hint
//! that device signed ([`ScopedLinkDisplayHint`], verified against the
//! endpoint id as the link parses), a length-prefixed link extension region,
//! and a trailing checksum over everything before it. Version 5 carries the
//! extension region; version 4, which ended after the display hint, and every
//! earlier version are refused as unsupported. The hints' lists and name make the encoded
//! length variable, bounded by [`SCOPED_JOIN_LINK_VISIBLE_CHARS`]; `parse`
//! still bounds its input first, the same defensive posture every other link
//! parser in this codebase takes against attacker-supplied text. The
//! extension region carries no field this build knows; an unknown even field
//! is ignored, and an unknown critical one refuses the link with a clear
//! "update to open this link" error.
//!
//! What this module deliberately does **not** do: resolve a live address,
//! decide whether a Space currently lets a link admit, or dial anything.
//! Building a link from a running account and acting on one once parsed are
//! `scoped_room::join_link`'s and `scoped_room::join`'s jobs; this module is
//! only ever the text codec in between.

use data_encoding::BASE64URL_NOPAD;
use hub_core::{
    codec::{CanonicalWireError, UnknownPart},
    ids::{RoomId, RoomOperationId},
    scoped_link_extension::{
        SCOPED_LINK_EXTENSION_BYTES, ScopedLinkExtension, decode_prefixed, encode_prefixed,
    },
};
use hub_crypto::RoomJoinLinkKey;
use zeroize::Zeroizing;

use crate::{
    scoped_link_display_hint::{ScopedLinkDisplayHint, ScopedLinkDisplayHintError},
    scoped_room::ScopedEndpointHint,
};

pub const SCOPED_JOIN_LINK_PREFIX: &str = "yapjoin1:";
/// Version 5 added the length-prefixed extension region after the display
/// hint. A version 4 link is refused as unsupported.
const SCOPED_JOIN_LINK_VERSION: u8 = 5;
const CHECKSUM_BYTES: usize = 4;
const CHECKSUM_CONTEXT: &str = "hub.scoped-join-link-checksum.v1";
const SEED_BYTES: usize = 32;
/// Every byte of the binary form but the two hints: the version byte,
/// `room_id`, the link's id, the key's seed and the checksum.
const FIXED_BYTES: usize =
    1 + RoomId::BYTE_LEN + RoomOperationId::BYTE_LEN + SEED_BYTES + CHECKSUM_BYTES;
const MAX_BINARY_BYTES: usize = FIXED_BYTES
    + ScopedEndpointHint::MAX_ENCODED_BYTES
    + ScopedLinkDisplayHint::MAX_ENCODED_BYTES
    + 2
    + SCOPED_LINK_EXTENSION_BYTES;
/// The longest text [`ScopedJoinLink::into_text`] can produce: the prefix
/// plus the base64url (no pad) expansion of an endpoint hint at every bound
/// of its encoding, the longest display hint and the link extension at its
/// bound -- 6,971 characters, inside the desktop's 9,000-character
/// `yappers://spaces/join?link=` deep link, and mirrored as the desktop
/// frontend's `SCOPED_JOIN_LINK_MAX_CHARS`.
/// `parse`'s early length guard and the `OutputTooLong` preflight share this
/// one definition. A real link -- a few addresses, at most one relay URL, a
/// short name -- is a few hundred characters.
pub const SCOPED_JOIN_LINK_VISIBLE_CHARS: usize =
    SCOPED_JOIN_LINK_PREFIX.len() + (MAX_BINARY_BYTES * 4).div_ceil(3);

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
        if input.len() > SCOPED_JOIN_LINK_VISIBLE_CHARS {
            return Err(ScopedJoinLinkError::InputTooLong);
        }
        if !input.is_ascii() {
            return Err(ScopedJoinLinkError::NonAscii);
        }
        let body = input
            .strip_prefix(SCOPED_JOIN_LINK_PREFIX)
            .ok_or(ScopedJoinLinkError::InvalidPrefix)?;
        let binary = decode_base64url(body)?;
        // A link of an older version can be shorter than this one's fixed
        // part: its version is what refuses it.
        if binary
            .first()
            .is_some_and(|version| *version != SCOPED_JOIN_LINK_VERSION)
        {
            return Err(ScopedJoinLinkError::UnsupportedVersion);
        }
        if binary.len() < FIXED_BYTES || binary.len() > MAX_BINARY_BYTES {
            return Err(ScopedJoinLinkError::InvalidEncoding);
        }
        let canonical = Zeroizing::new(BASE64URL_NOPAD.encode(binary.as_slice()));
        if canonical.as_str() != body {
            return Err(ScopedJoinLinkError::InvalidEncoding);
        }
        let checksum_start = binary.len() - CHECKSUM_BYTES;
        if binary[checksum_start..] != checksum(&binary[..checksum_start]) {
            return Err(ScopedJoinLinkError::ChecksumMismatch);
        }

        let room_end = 1 + RoomId::BYTE_LEN;
        let link_end = room_end + RoomOperationId::BYTE_LEN;
        let seed_end = link_end + SEED_BYTES;
        let room_id = RoomId::from_bytes(fixed(&binary[1..room_end])?);
        let link_operation_id = RoomOperationId::from_bytes(fixed(&binary[room_end..link_end])?);
        if link_operation_id.as_bytes() == &[0; 32] {
            return Err(ScopedJoinLinkError::InvalidEncoding);
        }
        let mut seed = Zeroizing::new([0_u8; SEED_BYTES]);
        seed.copy_from_slice(&binary[link_end..seed_end]);
        let link_key = RoomJoinLinkKey::from_seed(seed);

        let (issuer_endpoint_hint, rest) =
            ScopedEndpointHint::decode(&binary[seed_end..checksum_start])
                .map_err(|_| ScopedJoinLinkError::InvalidEndpointHint)?;
        let (display_hint, rest) =
            ScopedLinkDisplayHint::decode_optional(rest).map_err(map_display_hint_error)?;
        let (extensions, rest) =
            decode_prefixed::<ScopedLinkExtension>(rest).map_err(map_extension_error)?;
        if !rest.is_empty() {
            return Err(ScopedJoinLinkError::InvalidEncoding);
        }

        let mut link = Self::new(room_id, link_operation_id, link_key, issuer_endpoint_hint)
            .with_display_hint(display_hint)?;
        link.extensions = extensions;
        Ok(link)
    }

    pub fn into_text(self) -> Result<String, ScopedJoinLinkError> {
        self.encode_text_with_limit(SCOPED_JOIN_LINK_VISIBLE_CHARS)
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

    /// `into_text` with an injectable visible-character ceiling, so the
    /// [`ScopedJoinLinkError::OutputTooLong`] path can be exercised in tests
    /// without needing a pathological input -- mirrors
    /// `scoped_invite_link::ScopedInviteLink`'s own test seam of the same
    /// shape.
    fn encode_text_with_limit(
        &self,
        visible_chars_limit: usize,
    ) -> Result<String, ScopedJoinLinkError> {
        let hint = self
            .issuer_endpoint_hint
            .encode()
            .map_err(|_| ScopedJoinLinkError::InvalidEndpointHint)?;
        let capacity = FIXED_BYTES
            + hint.len()
            + ScopedLinkDisplayHint::MAX_ENCODED_BYTES
            + 2
            + SCOPED_LINK_EXTENSION_BYTES;
        let mut binary = Zeroizing::new(Vec::with_capacity(capacity));
        binary.push(SCOPED_JOIN_LINK_VERSION);
        binary.extend_from_slice(self.room_id.as_bytes());
        binary.extend_from_slice(self.link_operation_id.as_bytes());
        binary.extend_from_slice(&self.link_key.seed()[..]);
        binary.extend_from_slice(&hint);
        ScopedLinkDisplayHint::encode_optional(self.display_hint.as_ref(), &mut binary)
            .map_err(map_display_hint_error)?;
        binary.extend_from_slice(&encode_prefixed(&self.extensions).map_err(map_extension_error)?);
        let checksum = checksum(&binary);
        binary.extend_from_slice(&checksum);

        let encoded = Zeroizing::new(BASE64URL_NOPAD.encode(&binary));
        let visible_len = SCOPED_JOIN_LINK_PREFIX.len() + encoded.len();
        if visible_len > visible_chars_limit {
            return Err(ScopedJoinLinkError::OutputTooLong);
        }
        let mut visible = String::with_capacity(visible_len);
        visible.push_str(SCOPED_JOIN_LINK_PREFIX);
        visible.push_str(&encoded);
        Ok(visible)
    }
}

fn fixed<const N: usize>(bytes: &[u8]) -> Result<[u8; N], ScopedJoinLinkError> {
    bytes
        .try_into()
        .map_err(|_| ScopedJoinLinkError::InvalidEncoding)
}

fn map_display_hint_error(error: ScopedLinkDisplayHintError) -> ScopedJoinLinkError {
    match error {
        ScopedLinkDisplayHintError::Malformed => ScopedJoinLinkError::InvalidDisplayHint,
        ScopedLinkDisplayHintError::UnknownCritical(field) => {
            ScopedJoinLinkError::UnknownCriticalExtension { field }
        }
    }
}

fn map_extension_error(error: CanonicalWireError) -> ScopedJoinLinkError {
    match error {
        CanonicalWireError::Unknown(UnknownPart::CriticalField(field)) => {
            ScopedJoinLinkError::UnknownCriticalExtension { field }
        }
        CanonicalWireError::ExtensionTooLarge { .. } | CanonicalWireError::BodyTooLarge { .. } => {
            ScopedJoinLinkError::ExtensionTooLarge
        }
        _ => ScopedJoinLinkError::InvalidEncoding,
    }
}

fn checksum(input: &[u8]) -> [u8; CHECKSUM_BYTES] {
    let derived = blake3::derive_key(CHECKSUM_CONTEXT, input);
    [derived[0], derived[1], derived[2], derived[3]]
}

fn decode_base64url(body: &str) -> Result<Zeroizing<Vec<u8>>, ScopedJoinLinkError> {
    let decoded_len = BASE64URL_NOPAD
        .decode_len(body.len())
        .map_err(|_| ScopedJoinLinkError::InvalidEncoding)?;
    let mut decoded = Zeroizing::new(vec![0_u8; decoded_len]);
    let written = BASE64URL_NOPAD
        .decode_mut(body.as_bytes(), decoded.as_mut_slice())
        .map_err(|_| ScopedJoinLinkError::InvalidEncoding)?;
    if written != decoded_len {
        return Err(ScopedJoinLinkError::InvalidEncoding);
    }
    Ok(decoded)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ScopedJoinLinkError {
    #[error("Scoped join link must contain only ASCII characters")]
    NonAscii,
    #[error("Scoped join link exceeds the visible character limit")]
    InputTooLong,
    #[error("Scoped join link prefix is invalid")]
    InvalidPrefix,
    #[error("Scoped join link encoding is invalid or non-canonical")]
    InvalidEncoding,
    #[error("Scoped join link version is unsupported")]
    UnsupportedVersion,
    #[error("Scoped join link checksum does not match")]
    ChecksumMismatch,
    /// ADR 0055 plan slice S17b: the link device's endpoint hint is
    /// malformed, over its bounds, or names no dialable address.
    #[error("Scoped join link endpoint hint is invalid")]
    InvalidEndpointHint,
    /// Test round 1, T8: the Space-name display hint is malformed, or the
    /// key of the link's endpoint did not sign it for this room.
    #[error("Scoped join link display hint is invalid")]
    InvalidDisplayHint,
    /// The link's extension region is longer than its format bound.
    #[error("Scoped join link extension is too large")]
    ExtensionTooLarge,
    /// A critical (odd) extension field this build does not know: the link
    /// needs a newer app to open it.
    #[error("Scoped join link needs a newer app for critical extension field {field}")]
    UnknownCriticalExtension { field: u16 },
    #[error("Scoped join link exceeds the visible character limit")]
    OutputTooLong,
}

#[cfg(test)]
mod tests {
    use hub_core::ids::IrohEndpointId;
    use hub_net::IrohEndpointAddr;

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

    /// `sample_link`'s fixed part with `hint` written in place of an encoded
    /// [`ScopedEndpointHint`], `display` after it -- where the display hint
    /// goes -- `extension` after that, and a checksum recomputed over all, so
    /// a test can put bytes the encoder never would behind a valid checksum.
    fn text_with_hint_bytes(hint: &[u8], display: &[u8], extension: &[u8]) -> String {
        let mut binary = vec![SCOPED_JOIN_LINK_VERSION];
        binary.extend_from_slice(sample_link().room_id().as_bytes());
        binary.extend_from_slice(sample_link().link_operation_id().as_bytes());
        binary.extend_from_slice(&link_key().seed()[..]);
        binary.extend_from_slice(hint);
        binary.extend_from_slice(display);
        binary.extend_from_slice(extension);
        let checksum = checksum(&binary);
        binary.extend_from_slice(&checksum);
        format!(
            "{SCOPED_JOIN_LINK_PREFIX}{}",
            BASE64URL_NOPAD.encode(&binary)
        )
    }

    /// Hint bytes in [`ScopedEndpointHint`]'s own encoding, from unchecked
    /// parts.
    fn raw_hint(direct: &[&str], relays: &[&str]) -> Vec<u8> {
        let iroh_endpoint_id = IrohEndpointId::from_bytes(*link_endpoint_id().as_bytes());
        postcard::to_allocvec(&(iroh_endpoint_id, direct, relays)).expect("encode raw hint")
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

        // The name changed in transit, behind a valid checksum.
        let valid_hint = sample_link()
            .issuer_endpoint_hint()
            .encode()
            .expect("encode hint");
        let mut display = Vec::new();
        ScopedLinkDisplayHint::encode_optional(Some(&hint), &mut display).unwrap();
        display[2] = b'C';
        assert_eq!(
            ScopedJoinLink::parse(&text_with_hint_bytes(&valid_hint, &display, &[0])),
            Err(ScopedJoinLinkError::InvalidDisplayHint)
        );
        assert_eq!(
            ScopedJoinLink::parse(&text_with_hint_bytes(&valid_hint, &[1], &[0])),
            Err(ScopedJoinLinkError::InvalidDisplayHint),
            "the old presence byte is no longer a hint"
        );
    }

    #[test]
    fn link_extension_round_trips_and_refuses_critical_over_length_and_truncation() {
        let valid_hint = sample_link()
            .issuer_endpoint_hint()
            .encode()
            .expect("encode hint");
        // Field 2, three bytes: an unknown even field is ignored and kept.
        let with_even = text_with_hint_bytes(&valid_hint, &[0], &[5, 2, 3, 1, 2, 3]);
        let parsed = ScopedJoinLink::parse(&with_even).expect("parse text");
        assert_eq!(parsed.into_text().expect("encode text"), with_even);

        assert_eq!(
            ScopedJoinLink::parse(&text_with_hint_bytes(&valid_hint, &[0], &[3, 5, 1, 0])),
            Err(ScopedJoinLinkError::UnknownCriticalExtension { field: 5 })
        );

        let mut over_length = vec![0x83, 0x04];
        over_length.extend(std::iter::repeat_n(0, 515));
        assert_eq!(
            ScopedJoinLink::parse(&text_with_hint_bytes(&valid_hint, &[0], &over_length)),
            Err(ScopedJoinLinkError::ExtensionTooLarge)
        );
        assert_eq!(
            ScopedJoinLink::parse(&text_with_hint_bytes(&valid_hint, &[0], &[5, 2, 3, 1])),
            Err(ScopedJoinLinkError::InvalidEncoding)
        );
    }

    #[test]
    fn the_display_hint_signature_covers_its_extension_region() {
        let extension: hub_core::scoped_link_extension::ScopedLinkHintExtension =
            postcard::from_bytes(&[4, 2, 2, 0xAA, 0xBB]).unwrap();
        let name = hub_core::room::RoomName::new("Book club".to_owned()).unwrap();
        let hint = ScopedLinkDisplayHint::sign_with_extension(
            &link_endpoint_secret(),
            sample_link().room_id(),
            name,
            extension,
        )
        .expect("a named hint");
        let mut display = Vec::new();
        ScopedLinkDisplayHint::encode_optional(Some(&hint), &mut display).unwrap();
        let value_at = display
            .windows(2)
            .position(|window| window == [0xAA, 0xBB])
            .expect("the extension value");
        display[value_at] ^= 1;
        let valid_hint = sample_link()
            .issuer_endpoint_hint()
            .encode()
            .expect("encode hint");
        assert_eq!(
            ScopedJoinLink::parse(&text_with_hint_bytes(&valid_hint, &display, &[0])),
            Err(ScopedJoinLinkError::InvalidDisplayHint)
        );
    }

    #[test]
    fn visible_chars_bound_matches_its_frontend_mirror() {
        // Mirrored by hand as the desktop frontend's
        // `SCOPED_JOIN_LINK_MAX_CHARS`: a change here must change it too.
        assert_eq!(SCOPED_JOIN_LINK_VISIBLE_CHARS, 6_971);
        let longest_name = "n".repeat(hub_core::limits::ROOM_NAME_BYTES);
        let encoded = sample_link()
            .with_display_hint(Some(signed_name(&link_endpoint_secret(), &longest_name)))
            .and_then(ScopedJoinLink::into_text)
            .expect("encode text");
        assert!(encoded.len() < SCOPED_JOIN_LINK_VISIBLE_CHARS);
    }

    #[test]
    fn encode_rejects_output_exceeding_visible_limit() {
        let link = sample_link();
        assert_eq!(
            link.encode_text_with_limit(0),
            Err(ScopedJoinLinkError::OutputTooLong)
        );
    }

    #[test]
    fn parser_rejects_malformed_and_tampered_text() {
        let encoded = sample_link().into_text().expect("encode text");

        let old_form = encoded.replacen(SCOPED_JOIN_LINK_PREFIX, "hubjoin1:", 1);
        assert_eq!(
            ScopedJoinLink::parse(&old_form),
            Err(ScopedJoinLinkError::InvalidPrefix)
        );

        assert_eq!(
            ScopedJoinLink::parse("yapjoin1:\u{015f}"),
            Err(ScopedJoinLinkError::NonAscii)
        );
        assert_eq!(
            ScopedJoinLink::parse("yapjoin2:AAAA"),
            Err(ScopedJoinLinkError::InvalidPrefix)
        );
        assert_eq!(
            ScopedJoinLink::parse(&"a".repeat(SCOPED_JOIN_LINK_VISIBLE_CHARS + 1)),
            Err(ScopedJoinLinkError::InputTooLong)
        );
        assert_eq!(
            ScopedJoinLink::parse(&(encoded.clone() + "=")),
            Err(ScopedJoinLinkError::InvalidEncoding)
        );

        let body = encoded.strip_prefix(SCOPED_JOIN_LINK_PREFIX).unwrap();
        let mut binary = BASE64URL_NOPAD.decode(body.as_bytes()).unwrap();

        // Truncated below the fixed fields: nothing left to hold a hint.
        let truncated = format!(
            "{SCOPED_JOIN_LINK_PREFIX}{}",
            BASE64URL_NOPAD.encode(&binary[..FIXED_BYTES - 1])
        );
        assert_eq!(
            ScopedJoinLink::parse(&truncated),
            Err(ScopedJoinLinkError::InvalidEncoding)
        );

        // A changed seed byte, behind the old checksum.
        let corrupt_index = 1 + 32 + 32;
        binary[corrupt_index] ^= 1;
        let tampered = format!(
            "{SCOPED_JOIN_LINK_PREFIX}{}",
            BASE64URL_NOPAD.encode(&binary)
        );
        assert_eq!(
            ScopedJoinLink::parse(&tampered),
            Err(ScopedJoinLinkError::ChecksumMismatch)
        );
        binary[corrupt_index] ^= 1;

        binary[0] = SCOPED_JOIN_LINK_VERSION + 1;
        let bad_version = format!(
            "{SCOPED_JOIN_LINK_PREFIX}{}",
            BASE64URL_NOPAD.encode(&binary)
        );
        assert_eq!(
            ScopedJoinLink::parse(&bad_version),
            Err(ScopedJoinLinkError::UnsupportedVersion)
        );
        // Another version is refused by its version even when the link is
        // shorter than this version's fixed part.
        let short_other_version = format!(
            "{SCOPED_JOIN_LINK_PREFIX}{}",
            BASE64URL_NOPAD.encode(&binary[..FIXED_BYTES - 1])
        );
        assert_eq!(
            ScopedJoinLink::parse(&short_other_version),
            Err(ScopedJoinLinkError::UnsupportedVersion)
        );
    }

    /// ADR 0055 plan slice S17b: the hint is checked like the rest of the
    /// link, each case behind a valid checksum so only the hint can fail.
    #[test]
    fn parser_rejects_a_malformed_or_oversized_endpoint_hint() {
        let valid_hint = sample_link()
            .issuer_endpoint_hint()
            .encode()
            .expect("encode hint");
        assert_eq!(
            ScopedJoinLink::parse(&text_with_hint_bytes(&valid_hint, &[0], &[0])),
            Ok(sample_link()),
            "the documented layout is exactly what the encoder writes"
        );
        assert_eq!(
            ScopedJoinLink::parse(&text_with_hint_bytes(&valid_hint, &[0, 0], &[0])),
            Err(ScopedJoinLinkError::InvalidEncoding),
            "a byte after the hints"
        );

        let too_many = (0..=hub_core::limits::ENDPOINT_DIRECT_ADDRESSES)
            .map(|offset| format!("127.0.0.1:{}", 9_000 + offset))
            .collect::<Vec<_>>();
        let too_many = too_many.iter().map(String::as_str).collect::<Vec<_>>();
        let too_long = "1".repeat(hub_core::limits::DIRECT_ADDRESS_STRING_BYTES + 1);
        for hint in [
            raw_hint(&[], &[]),
            raw_hint(&["127.0.0.1:9002", "127.0.0.1:9001"], &[]),
            raw_hint(&too_many, &[]),
            raw_hint(&[too_long.as_str()], &[]),
            raw_hint(&["not an address"], &[]),
            raw_hint(&[], &["not a url"]),
        ] {
            assert_eq!(
                ScopedJoinLink::parse(&text_with_hint_bytes(&hint, &[], &[])),
                Err(ScopedJoinLinkError::InvalidEndpointHint),
                "{hint:?}"
            );
        }
    }
}
