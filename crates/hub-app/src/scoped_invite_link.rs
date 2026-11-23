//! Opaque, canonical text codec for a scoped invite ticket.
//!
//! ADR 0055 plan slice S17. `ScopedInviteTicket` (`scoped_room`) derives no
//! serialization and nothing encodes it, so an invite cannot leave the
//! issuing process -- while the invitee is by definition on another
//! machine, which leaves G15's "out-of-band ticket" with no way to actually
//! travel. This module gives the ticket a shareable text form: an ASCII,
//! prefixed, single-token string that is safe to paste into a chat
//! message, carries its own version and checksum, and either parses back
//! to the exact ticket that was encoded or fails closed.
//!
//! Layout, before `BASE64URL_NOPAD` (version 3, test round 1 T8): a version
//! byte, the ticket's own `room_id` (fixed width), the issuing device's
//! [`ScopedEndpointHint`] in that type's own encoding (its endpoint id and
//! relay URLs, or a direct address only on a local-only endpoint; PRIV-2),
//! the optional Space-name display hint
//! that device signed ([`ScopedLinkDisplayHint`], verified against the
//! endpoint id as the link parses), a length-prefixed link extension region,
//! the `invite_operation` encoded through its canonical body
//! (`encode_descriptor`/`decode_descriptor`), and a trailing checksum over
//! everything before it. The extension region carries no field this build
//! knows; an unknown even field is ignored, and an unknown critical one
//! refuses the link with a clear "update to open this link" error. Version 2,
//! which carried no display hint, is refused as unsupported. `room_id` and the hints are
//! copied in and out directly rather than folded into the canonical body:
//! `CanonicalBody` is sealed to `hub-core`, so this crate cannot implement
//! it for an app-defined type such as `ScopedInviteTicket` itself. Only the
//! one field that already has a `hub-core` canonical encoding -- the
//! operation -- goes through that path; nothing here invents a second
//! serialization format for it.
//!
//! The hint is mandatory (ADR 0055 plan slice S17b, version 2 of this
//! layout; a version 1 link, which carried at most the issuer's bare
//! endpoint id, is refused as unsupported). A link is how an invitee finds
//! its issuer, and an endpoint id alone is dialable only where discovery
//! resolves ids -- never in local-only mode, where a native smoke found
//! every redemption failing at once -- so [`ScopedInviteLink::from_ticket`]
//! refuses a ticket that carries none
//! ([`ScopedInviteLinkError::MissingEndpointHint`]) and parsing refuses a
//! hint that is malformed, over its bounds or undialable
//! ([`ScopedInviteLinkError::InvalidEndpointHint`]).
//!
//! Parsing rejects a ticket whose explicit `room_id` disagrees with the
//! `room_id` the `invite_operation` itself binds
//! (`invite_operation.unsigned.id_body.scope.room_id`, validated as equal
//! to the operation's own `authority.space_scope` room id by
//! `RoomScopedOperationIdBody::validate_shape`): an invite link is
//! attacker-supplied input, and this is the one cheap structural
//! consistency check the operation's own shape affords at this boundary.
//!
//! What this module deliberately does **not** do: verify
//! `invite_operation`'s device signature. That stays the join exchange's
//! own job (`join::establish_and_join_scoped_session`), which already
//! checks it against the issuer's accepted authority before admitting
//! anything. A tampered or forged link either fails to parse here or fails
//! signature verification there; this module only ever hands the join
//! exchange a structurally well-formed, internally consistent ticket, never
//! a verified one.

use std::fmt;

use data_encoding::BASE64URL_NOPAD;
use hub_core::{
    codec::CanonicalBody, ids::RoomId, room_scoped_operation::SignedRoomScopedOperation,
};
use zeroize::{Zeroize, Zeroizing};

use crate::{
    scoped_link_display_hint::{ScopedLinkDisplayHint, ScopedLinkDisplayHintError},
    scoped_link_extension::{
        SCOPED_LINK_EXTENSION_BYTES, ScopedLinkExtension, ScopedLinkExtensionError, varint_len,
    },
    scoped_room::{ScopedEndpointHint, ScopedInviteTicket},
};

pub const SCOPED_INVITE_LINK_PREFIX: &str = "yapinvite1:";
const SCOPED_INVITE_LINK_VERSION: u8 = 3;
const CHECKSUM_BYTES: usize = 4;
const CHECKSUM_CONTEXT: &str = "hub.scoped-invite-link-checksum.v1";
/// Every byte of the binary form but the hints and the operation: the
/// version byte, `room_id` and the checksum.
const FIXED_BYTES: usize = 1 + RoomId::BYTE_LEN + CHECKSUM_BYTES;
/// Sized generously for any realistic `TARGET_INVITE_CREATED` ticket,
/// independent of `SignedRoomScopedOperation::MAX_BODY_BYTES` (which bounds
/// the decode below and is shared with much larger operation kinds, e.g.
/// messages, so it is not a useful size hint for an invite specifically).
/// Mirrored as the desktop frontend's `SCOPED_INVITE_LINK_MAX_CHARS`.
///
/// Worst case since test round 1, T8: the fixed 37 bytes, a hint at every
/// bound of its encoding (`ScopedEndpointHint::MAX_ENCODED_BYTES`, 4,154
/// bytes -- eight 256-byte direct addresses and four 512-byte relay URLs,
/// far longer than any real address), the longest display hint
/// (`ScopedLinkDisplayHint::MAX_ENCODED_BYTES`, 194 bytes) and a
/// `TARGET_INVITE_CREATED` operation naming all 32 causal parents it may
/// (about 1,540 bytes), the display hint at its bound (452 bytes) and the
/// link extension at its bound (514 bytes) come to about 6,700 bytes: under
/// this bound, and inside the desktop's 9,000-character
/// `yappers://spaces/join?link=` deep link. A real link -- a few addresses,
/// at most one relay URL, a short name, an invite naming one or two causal
/// parents -- is closer to 1,100 characters.
pub const SCOPED_INVITE_LINK_VISIBLE_CHARS: usize = 8_970;

/// Shareable scoped-invite locator (ADR 0055 plan slice S17). The signed
/// invite operation carried inside stays opaque outside this module, the
/// same way `RoomJoinLink` keeps its approval bearer data opaque.
#[derive(PartialEq, Eq)]
pub struct ScopedInviteLink {
    room_id: RoomId,
    invite_operation: SignedRoomScopedOperation,
    issuer_endpoint_hint: ScopedEndpointHint,
    /// The Space name the issuing device signed into the link (test round
    /// 1, T8).
    display_hint: Option<ScopedLinkDisplayHint>,
    extensions: ScopedLinkExtension,
}

impl ScopedInviteLink {
    /// Parses a string previously produced by [`Self::into_text`]. Does not
    /// verify `invite_operation`'s device signature -- see this module's
    /// doc comment for that boundary; the join exchange checks it.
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
        let binary = decode_base64url(body)?;

        if binary.len() < FIXED_BYTES {
            return Err(ScopedInviteLinkError::InvalidEncoding);
        }
        let canonical = Zeroizing::new(BASE64URL_NOPAD.encode(binary.as_slice()));
        if canonical.as_str() != body {
            return Err(ScopedInviteLinkError::InvalidEncoding);
        }
        if binary[0] != SCOPED_INVITE_LINK_VERSION {
            return Err(ScopedInviteLinkError::UnsupportedVersion);
        }
        let checksum_start = binary.len() - CHECKSUM_BYTES;
        if binary[checksum_start..] != checksum(&binary[..checksum_start]) {
            return Err(ScopedInviteLinkError::ChecksumMismatch);
        }

        let room_id_end = 1 + RoomId::BYTE_LEN;
        let mut room_id_bytes = [0_u8; RoomId::BYTE_LEN];
        room_id_bytes.copy_from_slice(&binary[1..room_id_end]);
        let room_id = RoomId::from_bytes(room_id_bytes);

        let (issuer_endpoint_hint, rest) =
            ScopedEndpointHint::decode(&binary[room_id_end..checksum_start])
                .map_err(|_| ScopedInviteLinkError::InvalidEndpointHint)?;
        let (display_hint, rest) =
            ScopedLinkDisplayHint::decode_optional(rest).map_err(map_display_hint_error)?;
        let (extensions, descriptor_bytes) =
            ScopedLinkExtension::read_prefixed(rest, SCOPED_LINK_EXTENSION_BYTES)
                .map_err(map_extension_error)?;
        let decoded = decode_descriptor::<SignedRoomScopedOperation>(descriptor_bytes);
        let invite_operation = decoded.map_err(|_| ScopedInviteLinkError::InvalidDescriptor)?;

        let ticket = ScopedInviteTicket {
            room_id,
            invite_operation,
            issuer_endpoint_hint: Some(issuer_endpoint_hint),
        };
        let mut link = Self::from_ticket(ticket)?.with_display_hint(display_hint)?;
        link.extensions = extensions;
        Ok(link)
    }

    pub fn into_text(self) -> Result<String, ScopedInviteLinkError> {
        self.encode_text()
    }

    #[must_use]
    pub fn room_id(&self) -> RoomId {
        self.room_id
    }

    /// The issuing device's dialable address this link carries (ADR 0055
    /// plan slice S17b).
    #[must_use]
    pub fn issuer_endpoint_hint(&self) -> &ScopedEndpointHint {
        &self.issuer_endpoint_hint
    }

    /// The Space name the issuing device signed into this link, if any
    /// (test round 1, T8).
    #[must_use]
    pub fn display_hint(&self) -> Option<&ScopedLinkDisplayHint> {
        self.display_hint.as_ref()
    }

    /// The invite operation this link carries, unverified (see this
    /// module's doc).
    #[must_use]
    pub fn invite_operation(&self) -> &SignedRoomScopedOperation {
        &self.invite_operation
    }

    /// This link carrying `display_hint` (test round 1, T8), which must be
    /// signed for its room by the key of the endpoint it names
    /// ([`ScopedInviteLinkError::InvalidDisplayHint`] otherwise); `None`
    /// carries none.
    pub fn with_display_hint(
        mut self,
        display_hint: Option<ScopedLinkDisplayHint>,
    ) -> Result<Self, ScopedInviteLinkError> {
        let endpoint_id = self.issuer_endpoint_hint.iroh_endpoint_id();
        if let Some(hint) = &display_hint
            && !hint.verifies(self.room_id, endpoint_id)
        {
            return Err(ScopedInviteLinkError::InvalidDisplayHint);
        }
        self.display_hint = display_hint;
        self.preflight_encode()?;
        Ok(self)
    }

    /// Recovers the wrapped ticket, e.g. to hand to
    /// `join::establish_and_join_scoped_session`; its
    /// `issuer_endpoint_hint` is always present, and the display hint,
    /// which no join reads, is dropped.
    pub fn into_ticket(self) -> ScopedInviteTicket {
        ScopedInviteTicket {
            room_id: self.room_id,
            invite_operation: self.invite_operation,
            issuer_endpoint_hint: Some(self.issuer_endpoint_hint),
        }
    }

    /// Wraps an already-issued ticket (see `ScopedRoomUseCases::invite`)
    /// once its sharer has attached its own device's endpoint hint,
    /// refusing one that carries none
    /// ([`ScopedInviteLinkError::MissingEndpointHint`]) and one whose
    /// `room_id` disagrees with what its own `invite_operation` binds. Does
    /// not verify the operation's signature; see this module's doc comment
    /// for that boundary.
    pub fn from_ticket(ticket: ScopedInviteTicket) -> Result<Self, ScopedInviteLinkError> {
        let ScopedInviteTicket {
            room_id,
            invite_operation,
            issuer_endpoint_hint,
        } = ticket;
        let issuer_endpoint_hint =
            issuer_endpoint_hint.ok_or(ScopedInviteLinkError::MissingEndpointHint)?;
        if invite_operation.unsigned.id_body.scope.room_id != room_id {
            return Err(ScopedInviteLinkError::RoomIdMismatch);
        }
        let link = Self {
            room_id,
            invite_operation,
            issuer_endpoint_hint,
            display_hint: None,
            extensions: ScopedLinkExtension::default(),
        };
        link.preflight_encode()?;
        Ok(link)
    }

    fn encode_text(&self) -> Result<String, ScopedInviteLinkError> {
        self.encode_text_with_limit(SCOPED_INVITE_LINK_VISIBLE_CHARS)
    }

    /// `encode_text` with an injectable visible-character ceiling, so the
    /// [`ScopedInviteLinkError::OutputTooLong`] path can be exercised in
    /// tests without needing a pathologically large ticket. Mirrors
    /// `hub_core::codec`'s own `encode_canonical_body_with_limit` test seam.
    fn encode_text_with_limit(
        &self,
        visible_chars_limit: usize,
    ) -> Result<String, ScopedInviteLinkError> {
        let hint = self
            .issuer_endpoint_hint
            .encode()
            .map_err(|_| ScopedInviteLinkError::InvalidEndpointHint)?;
        let descriptor = encode_descriptor(&self.invite_operation)?;

        let display_capacity = ScopedLinkDisplayHint::MAX_ENCODED_BYTES;
        let extension_capacity =
            varint_len(SCOPED_LINK_EXTENSION_BYTES) + SCOPED_LINK_EXTENSION_BYTES;
        let capacity =
            FIXED_BYTES + hint.len() + display_capacity + extension_capacity + descriptor.len();
        let mut binary = Zeroizing::new(Vec::with_capacity(capacity));
        binary.push(SCOPED_INVITE_LINK_VERSION);
        binary.extend_from_slice(self.room_id.as_bytes());
        binary.extend_from_slice(&hint);
        ScopedLinkDisplayHint::encode_optional(self.display_hint.as_ref(), &mut binary)
            .map_err(map_display_hint_error)?;
        self.extensions
            .write_prefixed(&mut binary, SCOPED_LINK_EXTENSION_BYTES)
            .map_err(map_extension_error)?;
        binary.extend_from_slice(&descriptor);
        let checksum = checksum(&binary);
        binary.extend_from_slice(&checksum);

        let encoded = Zeroizing::new(BASE64URL_NOPAD.encode(&binary));
        let prefix_len = SCOPED_INVITE_LINK_PREFIX.len();
        let mut visible = String::with_capacity(prefix_len + encoded.len());
        visible.push_str(SCOPED_INVITE_LINK_PREFIX);
        visible.push_str(&encoded);
        if visible.len() > visible_chars_limit {
            visible.zeroize();
            return Err(ScopedInviteLinkError::OutputTooLong);
        }
        Ok(visible)
    }

    fn preflight_encode(&self) -> Result<(), ScopedInviteLinkError> {
        let encoded = Zeroizing::new(self.encode_text()?);
        drop(encoded);
        Ok(())
    }
}

impl fmt::Debug for ScopedInviteLink {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let issuer_endpoint_id = self.issuer_endpoint_hint.iroh_endpoint_id();
        formatter
            .debug_struct("ScopedInviteLink")
            .field("room_id", &self.room_id)
            .field("issuer_endpoint_id", &issuer_endpoint_id)
            .finish_non_exhaustive()
    }
}

fn map_display_hint_error(error: ScopedLinkDisplayHintError) -> ScopedInviteLinkError {
    match error {
        ScopedLinkDisplayHintError::Malformed => ScopedInviteLinkError::InvalidDisplayHint,
        ScopedLinkDisplayHintError::UnknownCritical(field) => {
            ScopedInviteLinkError::UnknownCriticalExtension { field }
        }
    }
}

fn map_extension_error(error: ScopedLinkExtensionError) -> ScopedInviteLinkError {
    match error {
        ScopedLinkExtensionError::Malformed => ScopedInviteLinkError::InvalidEncoding,
        ScopedLinkExtensionError::TooLarge => ScopedInviteLinkError::ExtensionTooLarge,
        ScopedLinkExtensionError::UnknownCritical(field) => {
            ScopedInviteLinkError::UnknownCriticalExtension { field }
        }
    }
}

fn checksum(input: &[u8]) -> [u8; CHECKSUM_BYTES] {
    let derived = blake3::derive_key(CHECKSUM_CONTEXT, input);
    [derived[0], derived[1], derived[2], derived[3]]
}

fn decode_base64url(body: &str) -> Result<Zeroizing<Vec<u8>>, ScopedInviteLinkError> {
    let decoded_len = BASE64URL_NOPAD
        .decode_len(body.len())
        .map_err(|_| ScopedInviteLinkError::InvalidEncoding)?;
    let mut decoded = Zeroizing::new(vec![0_u8; decoded_len]);
    let written = BASE64URL_NOPAD
        .decode_mut(body.as_bytes(), decoded.as_mut_slice())
        .map_err(|_| ScopedInviteLinkError::InvalidEncoding)?;
    if written != decoded_len {
        return Err(ScopedInviteLinkError::InvalidEncoding);
    }
    Ok(decoded)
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
    /// ADR 0055 plan slice S17b: the issuer's endpoint hint inside the link
    /// is malformed, over its bounds, or names no dialable address.
    #[error("Scoped invite link issuer endpoint hint is invalid")]
    InvalidEndpointHint,
    /// Test round 1, T8: the Space-name display hint is malformed, or the
    /// key of the issuer's endpoint did not sign it for this room.
    #[error("Scoped invite link display hint is invalid")]
    InvalidDisplayHint,
    /// The link's extension region is longer than its format bound.
    #[error("Scoped invite link extension is too large")]
    ExtensionTooLarge,
    /// A critical (odd) extension field this build does not know: the link
    /// needs a newer app to open it.
    #[error("Scoped invite link needs a newer app for critical extension field {field}")]
    UnknownCriticalExtension { field: u16 },
    #[error("Scoped invite link operation is invalid")]
    InvalidDescriptor,
    #[error("Scoped invite link room id does not match the invite operation")]
    RoomIdMismatch,
    /// ADR 0055 plan slice S17b: the ticket carries no issuer endpoint hint
    /// to share, so the link could never be redeemed.
    #[error("Scoped invite link needs the issuer's endpoint hint")]
    MissingEndpointHint,
    #[error("Scoped invite link exceeds the visible character limit")]
    OutputTooLong,
}

#[cfg(test)]
mod tests {
    use hub_core::ids::{AccountId, IrohEndpointId};
    use std::sync::Arc;

    use hub_crypto::{DeviceKeyBundle, VaultPassword};
    use hub_net::IrohEndpointAddr;

    use crate::{HubApp, InitialVaultProtector, UnlockedLocalDevice};

    use super::*;

    /// One locally created account plus its data directory. Trimmed from
    /// `scoped_room::join_tests::TestAccount` to exactly what this file's
    /// tests need -- no networking and no second account, per that
    /// module's own doc comment about copying rather than sharing test
    /// helpers across sibling test modules.
    struct TestAccount {
        _dir: tempfile::TempDir,
        /// `Arc`, not a bare `HubApp`: `HubApp::scoped_rooms` takes
        /// `self: &Arc<Self>`, since the use cases it hands back keep the
        /// app alive for as long as they are held.
        app: Arc<HubApp>,
        unlocked: UnlockedLocalDevice,
    }

    impl TestAccount {
        fn create(password: &str) -> Self {
            let dir = tempfile::tempdir().expect("create test data directory");
            let app = Arc::new(HubApp::open(Some(dir.path())).expect("open app"));
            let vault_password = VaultPassword::new(password);
            app.create_account(InitialVaultProtector::Password(&vault_password))
                .expect("create account");
            let unlocked = app
                .unlock_local_device_password(&vault_password, 1)
                .expect("unlock device");
            Self {
                _dir: dir,
                app,
                unlocked,
            }
        }

        fn device(&self) -> &DeviceKeyBundle {
            self.unlocked.signing_device()
        }
    }

    fn issuer_endpoint_id() -> iroh::EndpointId {
        iroh::SecretKey::from_bytes(&[0x51; 32]).public()
    }

    /// The hint an issuing device attaches from its own live endpoint
    /// (ADR 0055 plan slice S17b): its relay URL alone, since PRIV-2 keeps a
    /// stranger-facing hint free of every LAN and public address.
    fn issuer_endpoint_hint() -> ScopedEndpointHint {
        let address = IrohEndpointAddr::new(issuer_endpoint_id())
            .with_ip_addr("192.168.1.20:4433".parse().unwrap())
            .with_ip_addr("127.0.0.1:4433".parse().unwrap())
            .with_relay_url("https://relay.example".parse().unwrap());
        ScopedEndpointHint::from_endpoint_addr(&address).expect("a dialable hint")
    }

    /// Creates a Space and issues one real invite ticket through
    /// `ScopedRoomUseCases::invite`, the way `scoped_room::join_tests`
    /// obtains one, rather than hand-building a `SignedRoomScopedOperation`
    /// here (its shape invariants are the reducer's to own, not this
    /// codec's to reconstruct), then attaches the issuer's endpoint hint
    /// the way a sharing device does.
    fn issued_ticket(password: &str) -> ScopedInviteTicket {
        let owner = TestAccount::create(password);
        let space = owner
            .app
            .scoped_rooms()
            .create_space(owner.device(), "Space", 1_000)
            .expect("create space");
        let target_account_id = AccountId::from_bytes([0x24; 32]);
        let ticket = owner
            .app
            .scoped_rooms()
            .invite(owner.device(), space.room_id, target_account_id, 1_010)
            .expect("invite target");
        assert_eq!(ticket.issuer_endpoint_hint, None);
        ScopedInviteTicket {
            issuer_endpoint_hint: Some(issuer_endpoint_hint()),
            ..ticket
        }
    }

    /// `ticket`'s text laid out exactly as this module's doc describes, but
    /// with `hint` written in place of an encoded [`ScopedEndpointHint`],
    /// `display` in place of the display hint and `extension` in place of the
    /// link extension, and a checksum recomputed over them, so a test can put
    /// bytes the encoder never would behind a valid checksum.
    fn text_with_hint_bytes(
        ticket: &ScopedInviteTicket,
        hint: &[u8],
        display: &[u8],
        extension: &[u8],
    ) -> String {
        let descriptor = encode_descriptor(&ticket.invite_operation).expect("encode operation");
        let mut binary = vec![SCOPED_INVITE_LINK_VERSION];
        binary.extend_from_slice(ticket.room_id.as_bytes());
        binary.extend_from_slice(hint);
        binary.extend_from_slice(display);
        binary.extend_from_slice(extension);
        binary.extend_from_slice(&descriptor);
        let checksum = checksum(&binary);
        binary.extend_from_slice(&checksum);
        format!(
            "{SCOPED_INVITE_LINK_PREFIX}{}",
            BASE64URL_NOPAD.encode(&binary)
        )
    }

    /// Hint bytes in [`ScopedEndpointHint`]'s own encoding, from unchecked
    /// parts.
    fn raw_hint(direct: &[&str], relays: &[&str]) -> Vec<u8> {
        let iroh_endpoint_id = IrohEndpointId::from_bytes(*issuer_endpoint_id().as_bytes());
        postcard::to_allocvec(&(iroh_endpoint_id, direct, relays)).expect("encode raw hint")
    }

    #[test]
    fn ticket_with_endpoint_hint_round_trips_as_canonical_text() {
        let ticket = issued_ticket("s17-hint-present-1");
        let room_id = ticket.room_id;
        let expected = ticket.clone();

        let link = ScopedInviteLink::from_ticket(ticket).expect("wrap ticket");
        let debug = format!("{link:?}");
        let encoded = link.into_text().expect("encode text");
        assert!(encoded.starts_with(SCOPED_INVITE_LINK_PREFIX));

        let parsed = ScopedInviteLink::parse(&encoded).expect("parse text");
        assert_eq!(parsed.room_id(), room_id);
        assert_eq!(parsed.issuer_endpoint_hint(), &issuer_endpoint_hint());
        assert_eq!(format!("{parsed:?}"), debug);
        assert_eq!(parsed.display_hint(), None);
        assert_eq!(parsed.into_ticket(), expected);
    }

    /// PRIV-2: an invite ticket handed to a stranger names the issuer's relay
    /// and no IP address, public or LAN.
    #[test]
    fn an_invite_ticket_carries_no_ip_address() {
        let address = IrohEndpointAddr::new(issuer_endpoint_id())
            .with_ip_addr("203.0.113.7:4433".parse().unwrap())
            .with_ip_addr("192.168.1.20:4433".parse().unwrap())
            .with_relay_url("https://relay.example".parse().unwrap());
        let ticket = ScopedInviteTicket {
            issuer_endpoint_hint: Some(
                ScopedEndpointHint::from_endpoint_addr(&address).expect("a dialable hint"),
            ),
            ..issued_ticket("priv2-no-ip-ticket")
        };
        let encoded = ScopedInviteLink::from_ticket(ticket)
            .and_then(ScopedInviteLink::into_text)
            .expect("encode text");
        let parsed = ScopedInviteLink::parse(&encoded).expect("parse text");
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

    /// Test round 1, T8: the issuer's signed Space name travels with the
    /// link and parses back; one the issuer's endpoint key did not sign, or
    /// one changed in transit, is refused.
    #[test]
    fn display_hint_round_trips_and_must_be_signed_by_the_issuers_endpoint() {
        let ticket = issued_ticket("t8-display-hint-1");
        let room_id = ticket.room_id;
        let name = |value: &str| hub_core::room::RoomName::new(value.to_owned()).unwrap();
        let issuer = iroh::SecretKey::from_bytes(&[0x51; 32]);
        let hint = ScopedLinkDisplayHint::sign(&issuer, room_id, name("Book club")).unwrap();

        let encoded = ScopedInviteLink::from_ticket(ticket.clone())
            .and_then(|link| link.with_display_hint(Some(hint.clone())))
            .and_then(ScopedInviteLink::into_text)
            .expect("encode a named link");
        let parsed = ScopedInviteLink::parse(&encoded).expect("parse text");
        assert_eq!(parsed.display_hint(), Some(&hint));
        assert_eq!(parsed.into_ticket().room_id, room_id);

        let stranger = iroh::SecretKey::from_bytes(&[0x52; 32]);
        let forged = ScopedLinkDisplayHint::sign(&stranger, room_id, name("Book club")).unwrap();
        assert_eq!(
            ScopedInviteLink::from_ticket(ticket.clone())
                .and_then(|link| link.with_display_hint(Some(forged)))
                .map(|_| ()),
            Err(ScopedInviteLinkError::InvalidDisplayHint)
        );

        let valid_hint = issuer_endpoint_hint().encode().expect("encode hint");
        let mut display = Vec::new();
        ScopedLinkDisplayHint::encode_optional(Some(&hint), &mut display).unwrap();
        display[2] = b'C';
        assert_eq!(
            ScopedInviteLink::parse(&text_with_hint_bytes(&ticket, &valid_hint, &display, &[0]))
                .map(|_| ()),
            Err(ScopedInviteLinkError::InvalidDisplayHint)
        );
    }

    #[test]
    fn invite_extension_round_trips_and_refuses_critical_over_length_and_truncation() {
        let ticket = issued_ticket("s17-extension-1");
        let mut link = ScopedInviteLink::from_ticket(ticket.clone()).expect("wrap ticket");
        link.extensions = ScopedLinkExtension::with_field(2, vec![7, 8, 9]);
        let encoded = link.into_text().expect("encode text");
        let parsed = ScopedInviteLink::parse(&encoded).expect("parse text");
        assert_eq!(parsed.extensions.field(2), Some([7, 8, 9].as_slice()));
        assert_eq!(parsed.into_ticket(), ticket.clone());

        let mut critical = ScopedInviteLink::from_ticket(ticket.clone()).expect("wrap ticket");
        critical.extensions = ScopedLinkExtension::with_field(5, vec![0]);
        let encoded = critical.into_text().expect("encode text");
        assert_eq!(
            ScopedInviteLink::parse(&encoded),
            Err(ScopedInviteLinkError::UnknownCriticalExtension { field: 5 })
        );

        let valid_hint = issuer_endpoint_hint().encode().expect("encode hint");
        assert_eq!(
            ScopedInviteLink::parse(&text_with_hint_bytes(
                &ticket,
                &valid_hint,
                &[0],
                &[0x81, 0x04]
            )),
            Err(ScopedInviteLinkError::ExtensionTooLarge)
        );
        assert_eq!(
            ScopedInviteLink::parse(&text_with_hint_bytes(
                &ticket,
                &valid_hint,
                &[0],
                &[4, 6, 1]
            )),
            Err(ScopedInviteLinkError::InvalidEncoding)
        );
    }

    #[test]
    fn the_display_hint_signature_covers_its_extension_region() {
        let ticket = issued_ticket("s17-hint-extension-1");
        let issuer = iroh::SecretKey::from_bytes(&[0x51; 32]);
        let name = |value: &str| hub_core::room::RoomName::new(value.to_owned()).unwrap();
        let hint = ScopedLinkDisplayHint::sign_with_extension(
            &issuer,
            ticket.room_id,
            name("Book club"),
            ScopedLinkExtension::with_field(2, vec![0xAA, 0xBB]),
        )
        .expect("a named hint");
        let mut display = Vec::new();
        ScopedLinkDisplayHint::encode_optional(Some(&hint), &mut display).unwrap();
        let value_at = display
            .windows(2)
            .position(|window| window == [0xAA, 0xBB])
            .expect("the extension value");
        display[value_at] ^= 1;
        let valid_hint = issuer_endpoint_hint().encode().expect("encode hint");
        assert_eq!(
            ScopedInviteLink::parse(&text_with_hint_bytes(&ticket, &valid_hint, &display, &[0]))
                .map(|_| ()),
            Err(ScopedInviteLinkError::InvalidDisplayHint)
        );
    }

    #[test]
    fn from_ticket_refuses_a_ticket_without_an_endpoint_hint() {
        let ticket = ScopedInviteTicket {
            issuer_endpoint_hint: None,
            ..issued_ticket("s17b-hint-absent-1")
        };
        assert_eq!(
            ScopedInviteLink::from_ticket(ticket),
            Err(ScopedInviteLinkError::MissingEndpointHint)
        );
    }

    #[test]
    fn from_ticket_rejects_room_id_inconsistent_with_the_invite_operation() {
        let ticket = issued_ticket("s17-room-id-mismatch-1");
        let mismatched = ScopedInviteTicket {
            room_id: RoomId::from_bytes([0xEE; 32]),
            ..ticket
        };
        assert_eq!(
            ScopedInviteLink::from_ticket(mismatched),
            Err(ScopedInviteLinkError::RoomIdMismatch)
        );
    }

    #[test]
    fn encode_rejects_output_exceeding_visible_limit() {
        let ticket = issued_ticket("s17-output-too-long-1");
        let link = ScopedInviteLink::from_ticket(ticket).expect("wrap ticket");
        assert_eq!(
            link.encode_text_with_limit(0),
            Err(ScopedInviteLinkError::OutputTooLong)
        );
    }

    #[test]
    fn parser_rejects_malformed_and_tampered_text() {
        let encoded = ScopedInviteLink::from_ticket(issued_ticket("s17-malformed-1"))
            .expect("wrap ticket")
            .into_text()
            .expect("encode text");

        let old_form = encoded.replacen(SCOPED_INVITE_LINK_PREFIX, "hubinvite1:", 1);
        assert_eq!(
            ScopedInviteLink::parse(&old_form),
            Err(ScopedInviteLinkError::InvalidPrefix)
        );

        assert_eq!(
            ScopedInviteLink::parse("yapinvite1:\u{015f}"),
            Err(ScopedInviteLinkError::NonAscii)
        );
        assert_eq!(
            ScopedInviteLink::parse("yapinvite2:AAAA"),
            Err(ScopedInviteLinkError::InvalidPrefix)
        );
        assert_eq!(
            ScopedInviteLink::parse(&"a".repeat(SCOPED_INVITE_LINK_VISIBLE_CHARS + 1)),
            Err(ScopedInviteLinkError::InputTooLong)
        );
        assert_eq!(
            ScopedInviteLink::parse(&(encoded.clone() + "=")),
            Err(ScopedInviteLinkError::InvalidEncoding)
        );

        let body = encoded.strip_prefix(SCOPED_INVITE_LINK_PREFIX).unwrap();
        let mut binary = BASE64URL_NOPAD.decode(body.as_bytes()).unwrap();

        let corrupt_index = binary.len() - CHECKSUM_BYTES - 1;
        binary[corrupt_index] ^= 1;
        let tampered = format!(
            "{SCOPED_INVITE_LINK_PREFIX}{}",
            BASE64URL_NOPAD.encode(&binary)
        );
        assert_eq!(
            ScopedInviteLink::parse(&tampered),
            Err(ScopedInviteLinkError::ChecksumMismatch)
        );
        binary[corrupt_index] ^= 1;

        // An unsupported version -- the hintless version 2 layout included --
        // is rejected before the checksum is even consulted, so it does not
        // need recomputing here.
        binary[0] = SCOPED_INVITE_LINK_VERSION - 1;
        let bad_version = format!(
            "{SCOPED_INVITE_LINK_PREFIX}{}",
            BASE64URL_NOPAD.encode(&binary)
        );
        assert_eq!(
            ScopedInviteLink::parse(&bad_version),
            Err(ScopedInviteLinkError::UnsupportedVersion)
        );
    }

    /// ADR 0055 plan slice S17b: the hint is checked like the rest of the
    /// link, each case behind a valid checksum so only the hint can fail.
    #[test]
    fn parser_rejects_a_malformed_or_oversized_endpoint_hint() {
        let ticket = issued_ticket("s17b-bad-hint-1");
        let valid_hint = issuer_endpoint_hint().encode().expect("encode hint");
        let valid = text_with_hint_bytes(&ticket, &valid_hint, &[0], &[0]);
        assert_eq!(
            ScopedInviteLink::from_ticket(ticket.clone())
                .and_then(ScopedInviteLink::into_text)
                .as_deref(),
            Ok(valid.as_str()),
            "the documented layout is exactly what the encoder writes"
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
                ScopedInviteLink::parse(&text_with_hint_bytes(&ticket, &hint, &[0], &[0])),
                Err(ScopedInviteLinkError::InvalidEndpointHint),
                "{hint:?}"
            );
        }
    }
}

#[cfg(test)]
mod link_text_vectors {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use std::collections::BTreeMap;

    use data_encoding::BASE64URL_NOPAD;
    use hub_core::{
        bounded::{BoundedBytes, BoundedVec},
        ids::{AccountId, ManifestId, RoomId, RoomOperationId},
        room::RoomName,
        room_operation::RoomOperationKind,
        room_scope::{RoomScopeIdBody, RoomScopeKind},
        room_scoped_operation::{
            RoomScopedGrantKind, RoomScopedGrantReference, RoomScopedOperationAuthority,
            RoomScopedOperationIdBody, RoomScopedOperationUnsigned, SignedRoomScopedOperation,
            derive_room_scoped_operation_id,
        },
        wire::WireVersion,
    };
    use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource, RoomJoinLinkKey};
    use hub_net::IrohEndpointAddr;
    use zeroize::Zeroizing;

    use crate::{
        SCOPED_JOIN_LINK_PREFIX, ScopedEndpointHint, ScopedInviteTicket, ScopedJoinLink,
        ScopedLinkDisplayHint,
    };

    use super::{SCOPED_INVITE_LINK_PREFIX, ScopedInviteLink};

    const ROOM_MARKER: u8 = 0x11;
    const DISPLAY_NAME: &str = "Yappers";

    struct PatternEntropy(u8);

    impl EntropySource for PatternEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            destination.fill(self.0);
            self.0 = self.0.wrapping_add(1);
            Ok(())
        }
    }

    fn room_id() -> RoomId {
        RoomId::from_bytes([ROOM_MARKER; 32])
    }

    fn endpoint_secret() -> iroh::SecretKey {
        iroh::SecretKey::from_bytes(&[0x42; 32])
    }

    fn endpoint_hint() -> ScopedEndpointHint {
        let address = IrohEndpointAddr::new(endpoint_secret().public())
            .with_ip_addr("127.0.0.1:4433".parse().unwrap())
            .with_relay_url("https://relay.example".parse().unwrap());
        ScopedEndpointHint::from_endpoint_addr(&address).expect("a dialable hint")
    }

    fn display_hint() -> ScopedLinkDisplayHint {
        ScopedLinkDisplayHint::sign(
            &endpoint_secret(),
            room_id(),
            RoomName::new(DISPLAY_NAME.to_owned()).unwrap(),
        )
        .expect("a named hint")
    }

    fn room_scope() -> RoomScopeIdBody {
        RoomScopeIdBody {
            version: WireVersion::new(),
            kind: RoomScopeKind::SPACE_GOVERNANCE,
            room_id: room_id(),
            channel_id: None,
            subject_account_id: None,
            authority_grant_id: None,
        }
    }

    /// A deterministic invite operation; the link codec only needs a canonical
    /// scoped operation whose scope names the ticket's room.
    fn invite_operation() -> SignedRoomScopedOperation {
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(5)).unwrap();
        let body = RoomScopedOperationIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            scope: room_scope(),
            author_account_id: AccountId::from_bytes([3; 32]),
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            author_manifest_id: ManifestId::from_bytes([6; 32]),
            author_seq: 1,
            previous_operation_id: None,
            causal_parents: BoundedVec::new(Vec::new()).unwrap(),
            authority: RoomScopedOperationAuthority {
                space_scope: room_scope(),
                channel_scope: None,
                authorizing_grant: RoomScopedGrantReference {
                    kind: RoomScopedGrantKind::PUBLIC_GENESIS,
                    operation_id: None,
                },
            },
            created_at_ms: 1_700_000_000_000,
            operation_kind: RoomOperationKind::GOVERNANCE,
            operation_body: BoundedBytes::new(vec![0x44]).unwrap(),
        };
        let operation_id = derive_room_scoped_operation_id(&body).unwrap();
        device
            .sign_room_scoped_operation(RoomScopedOperationUnsigned {
                version: WireVersion::new(),
                operation_id,
                id_body: body,
            })
            .unwrap()
    }

    fn invite_ticket() -> ScopedInviteTicket {
        ScopedInviteTicket {
            room_id: room_id(),
            invite_operation: invite_operation(),
            issuer_endpoint_hint: Some(endpoint_hint()),
        }
    }

    fn join_link() -> ScopedJoinLink {
        ScopedJoinLink::new(
            room_id(),
            RoomOperationId::from_bytes([0x33; 32]),
            RoomJoinLinkKey::from_seed(Zeroizing::new([0x44; 32])),
            endpoint_hint(),
        )
    }

    fn invite_text(with_display: bool) -> String {
        let link = ScopedInviteLink::from_ticket(invite_ticket()).expect("wrap ticket");
        let link = if with_display {
            link.with_display_hint(Some(display_hint()))
                .expect("the endpoint key signed it")
        } else {
            link
        };
        link.into_text().expect("encode text")
    }

    fn join_text(with_display: bool) -> String {
        let link = join_link();
        let link = if with_display {
            link.with_display_hint(Some(display_hint()))
                .expect("the endpoint key signed it")
        } else {
            link
        };
        link.into_text().expect("encode text")
    }

    fn vectors() -> Vec<(&'static str, Vec<u8>)> {
        vec![
            ("INVITE_LINK_TEXT", invite_text(false).into_bytes()),
            (
                "INVITE_LINK_TEXT_WITH_DISPLAY_HINT",
                invite_text(true).into_bytes(),
            ),
            ("JOIN_LINK_TEXT", join_text(false).into_bytes()),
            (
                "JOIN_LINK_TEXT_WITH_DISPLAY_HINT",
                join_text(true).into_bytes(),
            ),
        ]
    }

    const GOLDEN: &str = include_str!("../../../testdata/wire-protocol/link-text-vectors.txt");

    #[test]
    fn link_text_vectors_match_the_checked_in_file() {
        let expected = parse_vectors(GOLDEN);
        let actual = vectors();
        assert_eq!(actual.len(), 4, "vector count changed");
        assert_eq!(expected.len(), actual.len(), "vector count changed");
        for (name, bytes) in actual {
            assert_eq!(expected.get(name).expect(name), &bytes, "{name}");
        }
    }

    #[test]
    fn link_texts_parse_back_to_their_parts() {
        let operation = invite_operation();
        for (with_display, expected) in [(false, None), (true, Some(display_hint()))] {
            let text = invite_text(with_display);
            let parsed = ScopedInviteLink::parse(&text).expect("parse invite text");
            assert_eq!(parsed.room_id(), room_id());
            assert_eq!(parsed.invite_operation(), &operation);
            assert_eq!(parsed.issuer_endpoint_hint(), &endpoint_hint());
            assert_eq!(parsed.display_hint(), expected.as_ref());

            let text = join_text(with_display);
            let parsed = ScopedJoinLink::parse(&text).expect("parse join text");
            let expected_link = if with_display {
                join_link()
                    .with_display_hint(Some(display_hint()))
                    .expect("the endpoint key signed it")
            } else {
                join_link()
            };
            assert_eq!(parsed, expected_link);
            assert_eq!(parsed.room_id(), room_id());
            assert_eq!(
                parsed.link_operation_id(),
                RoomOperationId::from_bytes([0x33; 32])
            );
            assert_eq!(parsed.display_hint(), expected.as_ref());
        }
    }

    #[test]
    fn a_changed_name_character_makes_the_link_fail_to_parse() {
        let hint_len = endpoint_hint().encode().expect("encode hint").len();
        let invite_name_start = 1 + RoomId::BYTE_LEN + hint_len + 2;
        let join_name_start = 1 + RoomId::BYTE_LEN + RoomOperationId::BYTE_LEN + 32 + hint_len + 2;
        for (text, prefix, name_start, is_invite) in [
            (
                invite_text(true),
                SCOPED_INVITE_LINK_PREFIX,
                invite_name_start,
                true,
            ),
            (
                join_text(true),
                SCOPED_JOIN_LINK_PREFIX,
                join_name_start,
                false,
            ),
        ] {
            let body = text.strip_prefix(prefix).expect("link prefix");
            let mut binary = BASE64URL_NOPAD.decode(body.as_bytes()).expect("decode");
            assert_eq!(
                &binary[name_start..name_start + DISPLAY_NAME.len()],
                DISPLAY_NAME.as_bytes()
            );
            binary[name_start] = b'X';
            let tampered = format!("{prefix}{}", BASE64URL_NOPAD.encode(&binary));
            let rejected = if is_invite {
                ScopedInviteLink::parse(&tampered).is_err()
            } else {
                ScopedJoinLink::parse(&tampered).is_err()
            };
            assert!(rejected, "{prefix} link with a changed name parsed");
        }
    }

    #[test]
    #[ignore = "manual golden fixture regeneration"]
    fn print_link_text_vectors() {
        let mut rendered = String::from(
            "# Golden vectors for the invite and join link text formats (freeze W6).\n",
        );
        for (name, bytes) in vectors() {
            rendered.push_str(name);
            rendered.push('=');
            rendered.push_str(&data_encoding::HEXLOWER.encode(&bytes));
            rendered.push('\n');
        }
        if let Some(path) = std::env::var_os("HUB_GOLDEN_OUTPUT") {
            std::fs::write(path, rendered).expect("write requested golden output");
        } else {
            print!("{rendered}");
        }
    }

    fn parse_vectors(input: &str) -> BTreeMap<&str, Vec<u8>> {
        let mut vectors = BTreeMap::new();
        for line in input.lines() {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (name, hex) = line.split_once('=').expect("golden NAME=HEX line");
            let bytes = (0..hex.len())
                .step_by(2)
                .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
                .collect();
            assert!(vectors.insert(name, bytes).is_none(), "duplicate {name}");
        }
        vectors
    }
}
