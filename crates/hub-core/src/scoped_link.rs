//! The text forms of a Space's two links, the invite link (`yapinvite1:`) and the join link
//! (`yapjoin1:`): every byte of them, and nothing that needs a key or a network (ADR 0055 plan
//! slices S17, S17b and S25b1; 6e E1).
//!
//! Each is an ASCII, prefixed, single-token string that is safe to paste into a chat message. It
//! carries its own version and checksum, and either parses back to exactly the parts that were
//! encoded or fails closed. The prefixes differ, so one is never taken for the other.
//!
//! Both are `BASE64URL_NOPAD` over a version byte, the room id and their own fields, then the
//! link device's [`LinkEndpointHint`], its optional [`LinkDisplayHint`], the length-prefixed
//! link extension region ([`crate::scoped_link_extension`]) and a checksum over all of it:
//!
//! - an invite link ([`InviteLinkParts`]) puts the signed `invite_operation`, as its canonical
//!   body, between the extension region and the checksum;
//! - a join link ([`JoinLinkParts`]) puts the link's creation operation id and the link key's
//!   seed (fixed width) after the room id. **That seed is a secret**: buffers holding it are
//!   zeroizing, and the parts have no `Debug`.
//!
//! The extension region carries no field this build knows: an unknown even field is kept and
//! ignored, an unknown critical one refuses the link as needing a newer app.
//!
//! Parsing refuses an invite link whose own room id is not the one its operation binds. A link
//! is attacker-supplied input, and this is the one structural consistency check the operation's
//! shape affords here.
//!
//! What parsed parts do **not** show, and `hub_app::ScopedInviteLink`/`hub_app::ScopedJoinLink`
//! check on top: that the endpoint id is a valid key and that this key signed the display hint.
//! The invite operation's own signature is the join exchange's to check.

use std::net::SocketAddr;

use data_encoding::BASE64URL_NOPAD;
use serde::Serialize;
use zeroize::{Zeroize, Zeroizing};

use crate::{
    bounded::{BoundedString, LimitError},
    codec::{CanonicalBody, CanonicalWireError, UnknownPart},
    domains::{SignatureDomain, signature_preimage},
    ids::{IrohEndpointId, RoomId, RoomOperationId},
    limits::{
        DIRECT_ADDRESS_STRING_BYTES, ENDPOINT_DIRECT_ADDRESSES, RELAY_URL_BYTES, RELAY_URLS,
        ROOM_NAME_BYTES,
    },
    manifest::{DirectAddresses, RelayUrls},
    room::RoomName,
    room_scoped_operation::SignedRoomScopedOperation,
    scoped_link_extension::{
        SCOPED_LINK_EXTENSION_BYTES, SCOPED_LINK_HINT_EXTENSION_BYTES, ScopedLinkExtension,
        ScopedLinkHintExtension, decode_prefixed, encode_prefixed,
    },
};

const CHECKSUM_BYTES: usize = 4;

pub const SCOPED_INVITE_LINK_PREFIX: &str = "yapinvite1:";
const INVITE_LINK_VERSION: u8 = 1;
const INVITE_CHECKSUM_CONTEXT: &str = "hub.scoped-invite-link-checksum.v1";
/// Every byte of an invite link's binary form but the hints, the extension and the operation:
/// the version byte, the room id and the checksum.
const INVITE_FIXED_BYTES: usize = 1 + RoomId::BYTE_LEN + CHECKSUM_BYTES;
/// Sized generously for any realistic `TARGET_INVITE_CREATED` ticket, independent of
/// `SignedRoomScopedOperation::MAX_BODY_BYTES` (which bounds the decode below and is shared with
/// much larger operation kinds, e.g. messages, so it is not a useful size hint for an invite
/// specifically). Mirrored as the desktop frontend's `SCOPED_INVITE_LINK_MAX_CHARS`.
///
/// Worst case since test round 1, T8: the fixed 37 bytes, a hint at every bound of its encoding
/// ([`LinkEndpointHint::MAX_ENCODED_BYTES`], 4,154 bytes -- eight 256-byte direct addresses and
/// four 512-byte relay URLs, far longer than any real address), the display hint at its bound
/// (452 bytes), the link extension at its bound (514 bytes) and a `TARGET_INVITE_CREATED`
/// operation naming all 32 causal parents it may (about 1,540 bytes) come to about 6,700 bytes:
/// under this bound, and inside the desktop's 9,000-character `yappers://spaces/join?link=` deep
/// link. A real link -- a few addresses, at most one relay URL, a short name, an invite naming
/// one or two causal parents -- is closer to 1,100 characters.
pub const SCOPED_INVITE_LINK_VISIBLE_CHARS: usize = 8_970;

pub const SCOPED_JOIN_LINK_PREFIX: &str = "yapjoin1:";
const JOIN_LINK_VERSION: u8 = 1;
const JOIN_CHECKSUM_CONTEXT: &str = "hub.scoped-join-link-checksum.v1";
/// The width of a join link key's seed.
pub const JOIN_LINK_SEED_BYTES: usize = 32;
/// Every byte of a join link's binary form but the hints and the extension: the version byte,
/// the room id, the link's id, the key's seed and the checksum.
const JOIN_FIXED_BYTES: usize =
    1 + RoomId::BYTE_LEN + RoomOperationId::BYTE_LEN + JOIN_LINK_SEED_BYTES + CHECKSUM_BYTES;
/// bound: object -- the size of one item; nothing accumulates.
const JOIN_MAX_BINARY_BYTES: usize = JOIN_FIXED_BYTES
    + LinkEndpointHint::MAX_ENCODED_BYTES
    + LinkDisplayHint::MAX_ENCODED_BYTES
    + 2
    + SCOPED_LINK_EXTENSION_BYTES;
/// The longest text a join link can have: the prefix plus the base64url (no pad) expansion of an
/// endpoint hint at every bound of its encoding, the longest display hint and the link extension
/// at its bound -- 6,971 characters, inside the desktop's 9,000-character
/// `yappers://spaces/join?link=` deep link, and mirrored as the desktop frontend's
/// `SCOPED_JOIN_LINK_MAX_CHARS`. The early length guard and the output check share this one
/// definition. A real link -- a few addresses, at most one relay URL, a short name -- is a few
/// hundred characters.
pub const SCOPED_JOIN_LINK_VISIBLE_CHARS: usize =
    SCOPED_JOIN_LINK_PREFIX.len() + (JOIN_MAX_BINARY_BYTES * 4).div_ceil(3);

/// A link device's address as its link carries it: the endpoint id plus the direct addresses and
/// relay URLs it can be reached at. Every value names at least one of them, both lists are
/// strictly sorted and unique, and every entry has the syntax of a socket address or a URL.
/// Whether the id is a valid key is not checked here.
///
/// Its binary form is the postcard encoding of the id and the two lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkEndpointHint {
    iroh_endpoint_id: IrohEndpointId,
    direct_addresses: DirectAddresses,
    relay_urls: RelayUrls,
}

impl LinkEndpointHint {
    /// The most bytes [`Self::encode`] can produce: the id's fixed width, then each list's count
    /// prefix and every entry at its own length bound with its length prefix, as postcard's
    /// varints encode them (4,154 bytes today). A bound on the encoding, not on real addresses:
    /// a socket address's text is far shorter than a direct address's 256-byte bound.
    ///
    /// bound: object -- the size of one item; nothing accumulates.
    pub const MAX_ENCODED_BYTES: usize = IrohEndpointId::BYTE_LEN
        + postcard_varint_bytes(ENDPOINT_DIRECT_ADDRESSES)
        + ENDPOINT_DIRECT_ADDRESSES
            * (postcard_varint_bytes(DIRECT_ADDRESS_STRING_BYTES) + DIRECT_ADDRESS_STRING_BYTES)
        + postcard_varint_bytes(RELAY_URLS)
        + RELAY_URLS * (postcard_varint_bytes(RELAY_URL_BYTES) + RELAY_URL_BYTES);

    pub fn new(
        iroh_endpoint_id: IrohEndpointId,
        direct_addresses: DirectAddresses,
        relay_urls: RelayUrls,
    ) -> Result<Self, ScopedEndpointHintError> {
        if direct_addresses.is_empty() && relay_urls.is_empty() {
            return Err(ScopedEndpointHintError::NoAddress);
        }
        if !strictly_sorted(direct_addresses.as_slice()) || !strictly_sorted(relay_urls.as_slice())
        {
            return Err(ScopedEndpointHintError::Malformed);
        }
        let is_socket_address = |text: &BoundedString<DIRECT_ADDRESS_STRING_BYTES>| {
            text.as_str().parse::<SocketAddr>().is_ok()
        };
        let is_url = |text: &BoundedString<RELAY_URL_BYTES>| url::Url::parse(text.as_str()).is_ok();
        if !direct_addresses.as_slice().iter().all(is_socket_address)
            || !relay_urls.as_slice().iter().all(is_url)
        {
            return Err(ScopedEndpointHintError::Undialable);
        }
        Ok(Self {
            iroh_endpoint_id,
            direct_addresses,
            relay_urls,
        })
    }

    #[must_use]
    pub const fn iroh_endpoint_id(&self) -> IrohEndpointId {
        self.iroh_endpoint_id
    }

    #[must_use]
    pub const fn direct_addresses(&self) -> &DirectAddresses {
        &self.direct_addresses
    }

    #[must_use]
    pub const fn relay_urls(&self) -> &RelayUrls {
        &self.relay_urls
    }

    pub fn encode(&self) -> Result<Vec<u8>, ScopedEndpointHintError> {
        encode_endpoint_hint(
            self.iroh_endpoint_id,
            &self.direct_addresses,
            &self.relay_urls,
        )
    }

    /// Decodes one hint from the front of `bytes`, returning it and every byte after it. Fails
    /// closed on anything [`Self::encode`] could not have produced from a valid hint: a
    /// truncated or over-bound list, an entry that does not parse as an address, a list out of
    /// order or repeating an entry, no address at all, or a non-minimal length prefix.
    pub fn decode(bytes: &[u8]) -> Result<(Self, &[u8]), ScopedEndpointHintError> {
        let ((iroh_endpoint_id, direct_addresses, relay_urls), rest) =
            postcard::take_from_bytes::<(IrohEndpointId, DirectAddresses, RelayUrls)>(bytes)
                .map_err(|_| ScopedEndpointHintError::Malformed)?;
        let hint = Self::new(iroh_endpoint_id, direct_addresses, relay_urls)?;
        let consumed = bytes.len() - rest.len();
        if hint.encode()? != bytes[..consumed] {
            return Err(ScopedEndpointHintError::Malformed);
        }
        Ok((hint, rest))
    }
}

/// Why an endpoint hint could not be built or decoded (ADR 0055 plan slice S17b).
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ScopedEndpointHintError {
    /// The endpoint has no direct address and no relay URL: a peer could only dial its bare id,
    /// which resolves nowhere without discovery.
    #[error("the endpoint has no direct address or relay URL to share")]
    NoAddress,
    /// The endpoint has more direct addresses or relay URLs, or a longer one, than a hint holds.
    #[error("the endpoint's addresses exceed what a hint can carry: {0}")]
    Limit(#[from] LimitError),
    /// Encoded hint bytes that do not decode, list an entry out of order or twice, or use a
    /// non-minimal length prefix.
    #[error("the endpoint hint is malformed or not canonical")]
    Malformed,
    /// The endpoint id is not a valid key, or an address or relay URL does not parse.
    #[error("the endpoint hint names no dialable address")]
    Undialable,
}

fn encode_endpoint_hint(
    iroh_endpoint_id: IrohEndpointId,
    direct_addresses: &DirectAddresses,
    relay_urls: &RelayUrls,
) -> Result<Vec<u8>, ScopedEndpointHintError> {
    postcard::to_allocvec(&(iroh_endpoint_id, direct_addresses, relay_urls))
        .map_err(|_| ScopedEndpointHintError::Malformed)
}

fn strictly_sorted<const N: usize>(values: &[BoundedString<N>]) -> bool {
    values
        .windows(2)
        .all(|pair| pair[0].as_str() < pair[1].as_str())
}

/// Bytes postcard's variable-length integer takes for `value`: the count prefix of each list and
/// the length prefix of each entry [`LinkEndpointHint::encode`] writes.
const fn postcard_varint_bytes(value: usize) -> usize {
    let mut bytes = 1;
    let mut rest = value >> 7;
    while rest != 0 {
        bytes += 1;
        rest >>= 7;
    }
    bytes
}

const HINT_SIGNATURE_BYTES: usize = 64;
/// Presence `1`: a hint with a signed, length-prefixed extension region.
const PRESENCE_HINT_WITH_EXTENSION: u8 = 1;

/// The Space name a link device signed into its link (test round 1, T8), as the link carries it.
/// The signature is not verified here.
///
/// Its binary form: one presence byte (0 for none, 1 for a hint with an extension region; every
/// other value is refused); for a hint, one byte of name length (1 to [`ROOM_NAME_BYTES`]), the
/// name's UTF-8 bytes, the length-prefixed extension region
/// ([`SCOPED_LINK_HINT_EXTENSION_BYTES`]) and the 64-byte Ed25519 signature over
/// [`Self::signed_message`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkDisplayHint {
    space_name: RoomName,
    extension: ScopedLinkHintExtension,
    signature: [u8; HINT_SIGNATURE_BYTES],
}

impl LinkDisplayHint {
    /// The most bytes a link spends on an optional hint: the presence byte, the name length, the
    /// longest name, the extension's longest length-prefixed region and the signature.
    ///
    /// bound: object -- the size of one item; nothing accumulates.
    pub const MAX_ENCODED_BYTES: usize =
        1 + 1 + ROOM_NAME_BYTES + 2 + SCOPED_LINK_HINT_EXTENSION_BYTES + HINT_SIGNATURE_BYTES;

    /// `space_name` and `extension` under the signature `sign` makes over their message for
    /// `room_id`, so it covers the region too (future fields such as an icon). `None` for an
    /// empty name, which no link carries.
    #[must_use]
    pub fn signed_with(
        room_id: RoomId,
        space_name: RoomName,
        extension: ScopedLinkHintExtension,
        sign: impl FnOnce(&[u8]) -> [u8; HINT_SIGNATURE_BYTES],
    ) -> Option<Self> {
        if space_name.is_empty() {
            return None;
        }
        let mut hint = Self {
            space_name,
            extension,
            signature: [0; HINT_SIGNATURE_BYTES],
        };
        hint.signature = sign(&hint.signed_message(room_id)?);
        Some(hint)
    }

    #[must_use]
    pub fn space_name(&self) -> &str {
        self.space_name.as_str()
    }

    #[must_use]
    pub const fn signature(&self) -> &[u8; HINT_SIGNATURE_BYTES] {
        &self.signature
    }

    /// What the signature covers: the house transcript over the canonical room id, name and
    /// length-prefixed extension body. `None` when the extension does not encode.
    #[must_use]
    pub fn signed_message(&self, room_id: RoomId) -> Option<Vec<u8>> {
        #[derive(Serialize)]
        struct HintBody<'a> {
            room_id: RoomId,
            space_name: &'a str,
            extension: &'a [u8],
        }
        let extension = encode_prefixed(&self.extension).ok()?;
        let body = postcard::to_allocvec(&HintBody {
            room_id,
            space_name: self.space_name.as_str(),
            extension: &extension,
        })
        .expect("a bounded Space name and extension fit their hint body");
        let message = signature_preimage(SignatureDomain::ScopedLinkDisplayHint, &body)
            .expect("a bounded Space name and extension fit their signature transcript");
        Some(message)
    }

    /// Appends `hint`, or its absence, in a link's layout.
    pub fn encode_optional(
        hint: Option<&Self>,
        out: &mut Vec<u8>,
    ) -> Result<(), LinkDisplayHintError> {
        let Some(hint) = hint else {
            out.push(0);
            return Ok(());
        };
        let name = hint.space_name.as_str().as_bytes();
        out.push(PRESENCE_HINT_WITH_EXTENSION);
        // A `RoomName` holds at most `ROOM_NAME_BYTES` (128) bytes.
        out.push(u8::try_from(name.len()).map_err(|_| LinkDisplayHintError::Malformed)?);
        out.extend_from_slice(name);
        out.extend_from_slice(&encode_prefixed(&hint.extension)?);
        out.extend_from_slice(&hint.signature);
        Ok(())
    }

    /// Decodes an optional hint from the front of `bytes`, returning it and every byte after it.
    /// Fails closed on an unknown presence byte, an empty, over-long or non-UTF-8 name, a
    /// malformed or over-long extension, or a truncated hint.
    pub fn decode_optional(bytes: &[u8]) -> Result<(Option<Self>, &[u8]), LinkDisplayHintError> {
        let (&presence, rest) = bytes.split_first().ok_or(LinkDisplayHintError::Malformed)?;
        match presence {
            0 => return Ok((None, rest)),
            PRESENCE_HINT_WITH_EXTENSION => {}
            _ => return Err(LinkDisplayHintError::Malformed),
        }
        let (&name_len, rest) = rest.split_first().ok_or(LinkDisplayHintError::Malformed)?;
        let name_len = usize::from(name_len);
        if name_len == 0 || name_len > ROOM_NAME_BYTES {
            return Err(LinkDisplayHintError::Malformed);
        }
        let (name, rest) = rest
            .split_at_checked(name_len)
            .ok_or(LinkDisplayHintError::Malformed)?;
        let (extension, rest) = decode_prefixed::<ScopedLinkHintExtension>(rest)?;
        let (signature, rest) = rest
            .split_first_chunk::<HINT_SIGNATURE_BYTES>()
            .ok_or(LinkDisplayHintError::Malformed)?;
        let name = std::str::from_utf8(name).map_err(|_| LinkDisplayHintError::Malformed)?;
        let space_name =
            RoomName::new(name.to_owned()).map_err(|_| LinkDisplayHintError::Malformed)?;
        Ok((
            Some(Self {
                space_name,
                extension,
                signature: *signature,
            }),
            rest,
        ))
    }
}

/// Why a display hint does not encode or decode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkDisplayHintError {
    Malformed,
    UnknownCritical(u16),
}

impl From<CanonicalWireError> for LinkDisplayHintError {
    fn from(error: CanonicalWireError) -> Self {
        match error {
            CanonicalWireError::Unknown(UnknownPart::CriticalField(field)) => {
                Self::UnknownCritical(field)
            }
            _ => Self::Malformed,
        }
    }
}

/// The parts of an invite link's text (see the module doc for what they do not show).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InviteLinkParts {
    pub room_id: RoomId,
    pub endpoint_hint: LinkEndpointHint,
    pub display_hint: Option<LinkDisplayHint>,
    pub extensions: ScopedLinkExtension,
    pub invite_operation: SignedRoomScopedOperation,
}

impl InviteLinkParts {
    /// Parses a text [`encode_invite_link`] produced.
    pub fn parse(input: &str) -> Result<Self, ScopedInviteLinkError> {
        if input.len() > SCOPED_INVITE_LINK_VISIBLE_CHARS {
            return Err(ScopedInviteLinkError::InputTooLong);
        }
        if !input.is_ascii() {
            return Err(ScopedInviteLinkError::NonAscii);
        }
        let body = input
            .strip_prefix(SCOPED_INVITE_LINK_PREFIX)
            .ok_or(ScopedInviteLinkError::InvalidPrefix)?;
        let binary = decode_base64url(body).ok_or(ScopedInviteLinkError::InvalidEncoding)?;
        if binary.len() < INVITE_FIXED_BYTES || !is_canonical_base64url(&binary, body) {
            return Err(ScopedInviteLinkError::InvalidEncoding);
        }
        if binary[0] != INVITE_LINK_VERSION {
            return Err(ScopedInviteLinkError::UnsupportedVersion);
        }
        let fields = strip_checksum(INVITE_CHECKSUM_CONTEXT, &binary)
            .ok_or(ScopedInviteLinkError::ChecksumMismatch)?;

        let (room_id, rest) =
            take_fixed(&fields[1..]).ok_or(ScopedInviteLinkError::InvalidEncoding)?;
        let room_id = RoomId::from_bytes(room_id);
        let (endpoint_hint, rest) = LinkEndpointHint::decode(rest)
            .map_err(|_| ScopedInviteLinkError::InvalidEndpointHint)?;
        let (display_hint, rest) = LinkDisplayHint::decode_optional(rest)?;
        let (extensions, descriptor) = decode_prefixed::<ScopedLinkExtension>(rest)?;
        let invite_operation: SignedRoomScopedOperation = decode_descriptor(descriptor)?;
        if invite_operation.unsigned.id_body.scope.room_id != room_id {
            return Err(ScopedInviteLinkError::RoomIdMismatch);
        }
        Ok(Self {
            room_id,
            endpoint_hint,
            display_hint,
            extensions,
            invite_operation,
        })
    }

    pub fn encode(&self) -> Result<String, ScopedInviteLinkError> {
        encode_invite_link(
            self.room_id,
            &self.endpoint_hint,
            self.display_hint.as_ref(),
            &self.extensions,
            &self.invite_operation,
        )
    }
}

/// An invite link's text.
pub fn encode_invite_link(
    room_id: RoomId,
    endpoint_hint: &LinkEndpointHint,
    display_hint: Option<&LinkDisplayHint>,
    extensions: &ScopedLinkExtension,
    invite_operation: &SignedRoomScopedOperation,
) -> Result<String, ScopedInviteLinkError> {
    let hint = endpoint_hint
        .encode()
        .map_err(|_| ScopedInviteLinkError::InvalidEndpointHint)?;
    let descriptor = encode_descriptor(invite_operation)?;
    let capacity = INVITE_FIXED_BYTES
        + hint.len()
        + LinkDisplayHint::MAX_ENCODED_BYTES
        + 2
        + SCOPED_LINK_EXTENSION_BYTES
        + descriptor.len();
    let mut binary = Zeroizing::new(Vec::with_capacity(capacity));
    binary.push(INVITE_LINK_VERSION);
    binary.extend_from_slice(room_id.as_bytes());
    binary.extend_from_slice(&hint);
    LinkDisplayHint::encode_optional(display_hint, &mut binary)?;
    binary.extend_from_slice(&encode_prefixed(extensions)?);
    binary.extend_from_slice(&descriptor);
    visible_text(
        SCOPED_INVITE_LINK_PREFIX,
        INVITE_CHECKSUM_CONTEXT,
        binary,
        SCOPED_INVITE_LINK_VISIBLE_CHARS,
    )
    .ok_or(ScopedInviteLinkError::OutputTooLong)
}

/// The parts of a join link's text (see the module doc for what they do not show). No `Debug`:
/// the seed is the link's secret.
#[derive(Clone, PartialEq, Eq)]
pub struct JoinLinkParts {
    pub room_id: RoomId,
    /// The join link's `JOIN_LINK_CREATED` operation id.
    pub link_operation_id: RoomOperationId,
    pub link_key_seed: Zeroizing<[u8; JOIN_LINK_SEED_BYTES]>,
    pub endpoint_hint: LinkEndpointHint,
    pub display_hint: Option<LinkDisplayHint>,
    pub extensions: ScopedLinkExtension,
}

impl JoinLinkParts {
    /// Parses a text [`encode_join_link`] produced.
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
        let binary = decode_base64url(body).ok_or(ScopedJoinLinkError::InvalidEncoding)?;
        // A link of an older version can be shorter than this one's fixed part: its version is
        // what refuses it.
        if binary
            .first()
            .is_some_and(|version| *version != JOIN_LINK_VERSION)
        {
            return Err(ScopedJoinLinkError::UnsupportedVersion);
        }
        if !(JOIN_FIXED_BYTES..=JOIN_MAX_BINARY_BYTES).contains(&binary.len())
            || !is_canonical_base64url(&binary, body)
        {
            return Err(ScopedJoinLinkError::InvalidEncoding);
        }
        let fields = strip_checksum(JOIN_CHECKSUM_CONTEXT, &binary)
            .ok_or(ScopedJoinLinkError::ChecksumMismatch)?;

        let (room_id, rest) =
            take_fixed(&fields[1..]).ok_or(ScopedJoinLinkError::InvalidEncoding)?;
        let (link_operation_id, rest) =
            take_fixed(rest).ok_or(ScopedJoinLinkError::InvalidEncoding)?;
        if link_operation_id == [0; RoomOperationId::BYTE_LEN] {
            return Err(ScopedJoinLinkError::InvalidEncoding);
        }
        let (seed, rest) = rest
            .split_at_checked(JOIN_LINK_SEED_BYTES)
            .ok_or(ScopedJoinLinkError::InvalidEncoding)?;
        let mut link_key_seed = Zeroizing::new([0_u8; JOIN_LINK_SEED_BYTES]);
        link_key_seed.copy_from_slice(seed);
        let (endpoint_hint, rest) =
            LinkEndpointHint::decode(rest).map_err(|_| ScopedJoinLinkError::InvalidEndpointHint)?;
        let (display_hint, rest) = LinkDisplayHint::decode_optional(rest)?;
        let (extensions, rest) = decode_prefixed::<ScopedLinkExtension>(rest)?;
        if !rest.is_empty() {
            return Err(ScopedJoinLinkError::InvalidEncoding);
        }
        Ok(Self {
            room_id: RoomId::from_bytes(room_id),
            link_operation_id: RoomOperationId::from_bytes(link_operation_id),
            link_key_seed,
            endpoint_hint,
            display_hint,
            extensions,
        })
    }

    pub fn encode(&self) -> Result<String, ScopedJoinLinkError> {
        encode_join_link(
            self.room_id,
            self.link_operation_id,
            &self.link_key_seed,
            &self.endpoint_hint,
            self.display_hint.as_ref(),
            &self.extensions,
        )
    }
}

/// A join link's text.
pub fn encode_join_link(
    room_id: RoomId,
    link_operation_id: RoomOperationId,
    link_key_seed: &Zeroizing<[u8; JOIN_LINK_SEED_BYTES]>,
    endpoint_hint: &LinkEndpointHint,
    display_hint: Option<&LinkDisplayHint>,
    extensions: &ScopedLinkExtension,
) -> Result<String, ScopedJoinLinkError> {
    let hint = endpoint_hint
        .encode()
        .map_err(|_| ScopedJoinLinkError::InvalidEndpointHint)?;
    let mut binary = Zeroizing::new(Vec::with_capacity(JOIN_MAX_BINARY_BYTES));
    binary.push(JOIN_LINK_VERSION);
    binary.extend_from_slice(room_id.as_bytes());
    binary.extend_from_slice(link_operation_id.as_bytes());
    binary.extend_from_slice(&link_key_seed[..]);
    binary.extend_from_slice(&hint);
    LinkDisplayHint::encode_optional(display_hint, &mut binary)?;
    binary.extend_from_slice(&encode_prefixed(extensions)?);
    visible_text(
        SCOPED_JOIN_LINK_PREFIX,
        JOIN_CHECKSUM_CONTEXT,
        binary,
        SCOPED_JOIN_LINK_VISIBLE_CHARS,
    )
    .ok_or(ScopedJoinLinkError::OutputTooLong)
}

fn checksum(context: &str, input: &[u8]) -> [u8; CHECKSUM_BYTES] {
    let derived = blake3::derive_key(context, input);
    [derived[0], derived[1], derived[2], derived[3]]
}

/// `binary` without its trailing checksum, when that is the checksum of the rest.
fn strip_checksum<'a>(context: &str, binary: &'a [u8]) -> Option<&'a [u8]> {
    let (fields, found) = binary.split_last_chunk::<CHECKSUM_BYTES>()?;
    (*found == checksum(context, fields)).then_some(fields)
}

/// `prefix` and the base64url form of `binary` with its checksum appended; `None` over `limit`
/// characters.
fn visible_text(
    prefix: &str,
    context: &str,
    mut binary: Zeroizing<Vec<u8>>,
    limit: usize,
) -> Option<String> {
    let sum = checksum(context, &binary);
    binary.extend_from_slice(&sum);
    let mut visible =
        String::with_capacity(prefix.len() + BASE64URL_NOPAD.encode_len(binary.len()));
    visible.push_str(prefix);
    BASE64URL_NOPAD.encode_append(&binary, &mut visible);
    if visible.len() > limit {
        visible.zeroize();
        return None;
    }
    Some(visible)
}

fn take_fixed<const N: usize>(bytes: &[u8]) -> Option<([u8; N], &[u8])> {
    let (fixed, rest) = bytes.split_first_chunk::<N>()?;
    Some((*fixed, rest))
}

fn decode_base64url(body: &str) -> Option<Zeroizing<Vec<u8>>> {
    let decoded_len = BASE64URL_NOPAD.decode_len(body.len()).ok()?;
    let mut decoded = Zeroizing::new(vec![0_u8; decoded_len]);
    let written = BASE64URL_NOPAD
        .decode_mut(body.as_bytes(), decoded.as_mut_slice())
        .ok()?;
    (written == decoded_len).then_some(decoded)
}

fn is_canonical_base64url(binary: &[u8], body: &str) -> bool {
    Zeroizing::new(BASE64URL_NOPAD.encode(binary)).as_str() == body
}

fn encode_descriptor<T: CanonicalBody>(
    value: &T,
) -> Result<Zeroizing<Vec<u8>>, ScopedInviteLinkError> {
    value
        .validate_shape()
        .map_err(|_| ScopedInviteLinkError::InvalidDescriptor)?;
    let encoded_len = postcard::experimental::serialized_size(value)
        .map_err(|_| ScopedInviteLinkError::InvalidDescriptor)?;
    if encoded_len > T::MAX_BODY_BYTES {
        return Err(ScopedInviteLinkError::InvalidDescriptor);
    }

    let mut encoded = Zeroizing::new(vec![0_u8; encoded_len]);
    let written = postcard::to_slice(value, encoded.as_mut_slice())
        .map_err(|_| ScopedInviteLinkError::InvalidDescriptor)?
        .len();
    if written != encoded_len {
        return Err(ScopedInviteLinkError::InvalidDescriptor);
    }
    Ok(encoded)
}

fn decode_descriptor<T: CanonicalBody>(bytes: &[u8]) -> Result<T, ScopedInviteLinkError> {
    if bytes.len() > T::MAX_BODY_BYTES {
        return Err(ScopedInviteLinkError::InvalidDescriptor);
    }
    let (value, remainder) = postcard::take_from_bytes::<T>(bytes)
        .map_err(|_| ScopedInviteLinkError::InvalidDescriptor)?;
    if !remainder.is_empty() || value.validate_shape().is_err() {
        return Err(ScopedInviteLinkError::InvalidDescriptor);
    }
    let canonical = encode_descriptor(&value)?;
    if canonical.as_slice() != bytes {
        return Err(ScopedInviteLinkError::InvalidDescriptor);
    }
    Ok(value)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ScopedInviteLinkError {
    #[error("Scoped invite link must contain only ASCII characters")]
    NonAscii,
    #[error("Scoped invite link exceeds the visible character limit")]
    InputTooLong,
    #[error("Scoped invite link prefix is invalid")]
    InvalidPrefix,
    #[error("Scoped invite link encoding is invalid or non-canonical")]
    InvalidEncoding,
    #[error("Scoped invite link version is unsupported")]
    UnsupportedVersion,
    #[error("Scoped invite link checksum does not match")]
    ChecksumMismatch,
    /// ADR 0055 plan slice S17b: the issuer's endpoint hint inside the link is malformed, over
    /// its bounds, or names no dialable address.
    #[error("Scoped invite link issuer endpoint hint is invalid")]
    InvalidEndpointHint,
    /// Test round 1, T8: the Space-name display hint is malformed, or the key of the issuer's
    /// endpoint did not sign it for this room.
    #[error("Scoped invite link display hint is invalid")]
    InvalidDisplayHint,
    /// The link's extension region is longer than its format bound.
    #[error("Scoped invite link extension is too large")]
    ExtensionTooLarge,
    /// A critical (odd) extension field this build does not know: the link needs a newer app to
    /// open it.
    #[error("Scoped invite link needs a newer app for critical extension field {field}")]
    UnknownCriticalExtension { field: u16 },
    #[error("Scoped invite link operation is invalid")]
    InvalidDescriptor,
    #[error("Scoped invite link room id does not match the invite operation")]
    RoomIdMismatch,
    /// ADR 0055 plan slice S17b: the ticket carries no issuer endpoint hint to share, so the
    /// link could never be redeemed.
    #[error("Scoped invite link needs the issuer's endpoint hint")]
    MissingEndpointHint,
    #[error("Scoped invite link exceeds the visible character limit")]
    OutputTooLong,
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
    /// ADR 0055 plan slice S17b: the link device's endpoint hint is malformed, over its bounds,
    /// or names no dialable address.
    #[error("Scoped join link endpoint hint is invalid")]
    InvalidEndpointHint,
    /// Test round 1, T8: the Space-name display hint is malformed, or the key of the link's
    /// endpoint did not sign it for this room.
    #[error("Scoped join link display hint is invalid")]
    InvalidDisplayHint,
    /// The link's extension region is longer than its format bound.
    #[error("Scoped join link extension is too large")]
    ExtensionTooLarge,
    /// A critical (odd) extension field this build does not know: the link needs a newer app to
    /// open it.
    #[error("Scoped join link needs a newer app for critical extension field {field}")]
    UnknownCriticalExtension { field: u16 },
    #[error("Scoped join link exceeds the visible character limit")]
    OutputTooLong,
}

/// What the display hint's and the extension region's own errors mean for a link, the same for
/// both kinds.
macro_rules! link_errors_from_parts {
    ($error:ident) => {
        impl From<LinkDisplayHintError> for $error {
            fn from(error: LinkDisplayHintError) -> Self {
                match error {
                    LinkDisplayHintError::Malformed => Self::InvalidDisplayHint,
                    LinkDisplayHintError::UnknownCritical(field) => {
                        Self::UnknownCriticalExtension { field }
                    }
                }
            }
        }

        impl From<CanonicalWireError> for $error {
            fn from(error: CanonicalWireError) -> Self {
                match error {
                    CanonicalWireError::Unknown(UnknownPart::CriticalField(field)) => {
                        Self::UnknownCriticalExtension { field }
                    }
                    CanonicalWireError::ExtensionTooLarge { .. }
                    | CanonicalWireError::BodyTooLarge { .. } => Self::ExtensionTooLarge,
                    _ => Self::InvalidEncoding,
                }
            }
        }
    };
}
link_errors_from_parts!(ScopedInviteLinkError);
link_errors_from_parts!(ScopedJoinLinkError);

#[cfg(test)]
mod tests;
