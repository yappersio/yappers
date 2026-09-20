//! Opaque, canonical text codec for a scoped invite ticket.
//!
//! ADR 0055 plan slice S17. `ScopedInviteTicket` (`scoped_room`) derives no
//! serialization and nothing encodes it, so an invite cannot leave the
//! issuing process -- while the invitee is by definition on another
//! machine, which leaves G15's "out-of-band ticket" with no way to actually
//! travel. This module gives the ticket the same kind of shareable text
//! form `room_join_link` already gives `RoomJoinLink` on the legacy path:
//! an ASCII, prefixed, single-token string that is safe to paste into a
//! chat message, carries its own version and checksum, and either parses
//! back to the exact ticket that was encoded or fails closed.
//!
//! Layout, before `BASE64URL_NOPAD`: a version byte, a hint-presence tag
//! byte, the ticket's own `room_id` (fixed width), the
//! `issuer_endpoint_hint`'s `IrohEndpointId` when the tag says it is
//! present, the `invite_operation` encoded through the same canonical-body
//! codec `room_join_link` uses for its own descriptors
//! (`encode_descriptor`/`decode_descriptor`, parameterized here over
//! `SignedRoomScopedOperation` instead of a join descriptor type), and a
//! trailing checksum. `room_id` and the hint are plain fixed-width fields
//! copied in and out directly rather than folded into the canonical body:
//! `CanonicalBody` is sealed to `hub-core`, so this crate cannot implement
//! it for an app-defined type such as `ScopedInviteTicket` itself. Only the
//! one field that already has a `hub-core` canonical encoding -- the
//! operation -- goes through that path; nothing here invents a second
//! serialization format for it.
//!
//! Parsing rejects a ticket whose explicit `room_id` disagrees with the
//! `room_id` the `invite_operation` itself binds
//! (`invite_operation.unsigned.id_body.scope.room_id`, validated as equal
//! to the operation's own `authority.space_proof` room id by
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
    codec::CanonicalBody,
    ids::{IrohEndpointId, RoomId},
    room_scoped_operation::SignedRoomScopedOperation,
};
use zeroize::{Zeroize, Zeroizing};

use crate::scoped_room::{ScopedInviteEndpointHint, ScopedInviteTicket};

pub const SCOPED_INVITE_LINK_PREFIX: &str = "hubinvite1:";
const SCOPED_INVITE_LINK_VERSION: u8 = 1;
const HINT_ABSENT_TAG: u8 = 0;
const HINT_PRESENT_TAG: u8 = 1;
const CHECKSUM_BYTES: usize = 4;
const CHECKSUM_CONTEXT: &str = "hub.scoped-invite-link-checksum.v1";
/// Sized generously for any realistic `TARGET_INVITE_CREATED` ticket,
/// independent of `SignedRoomScopedOperation::MAX_BODY_BYTES` (which bounds
/// the decode below and is shared with much larger operation kinds, e.g.
/// messages, so it is not a useful size hint for an invite specifically).
/// Mirrors `room_join_link::ROOM_JOIN_LINK_VISIBLE_CHARS`'s own reasoning
/// and magnitude.
pub const SCOPED_INVITE_LINK_VISIBLE_CHARS: usize = 8 * 1_024;

/// Shareable scoped-invite locator (ADR 0055 plan slice S17). The signed
/// invite operation carried inside stays opaque outside this module, the
/// same way `RoomJoinLink` keeps its approval bearer data opaque.
#[derive(PartialEq, Eq)]
pub struct ScopedInviteLink {
    ticket: ScopedInviteTicket,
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

        if binary.len() < 2 + RoomId::BYTE_LEN + CHECKSUM_BYTES {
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

        let room_id_end = 2 + RoomId::BYTE_LEN;
        let mut room_id_bytes = [0_u8; RoomId::BYTE_LEN];
        room_id_bytes.copy_from_slice(&binary[2..room_id_end]);
        let room_id = RoomId::from_bytes(room_id_bytes);

        let (issuer_endpoint_hint, descriptor_start) = match binary[1] {
            HINT_ABSENT_TAG => (None, room_id_end),
            HINT_PRESENT_TAG => {
                let hint_end = room_id_end + IrohEndpointId::BYTE_LEN;
                if hint_end > checksum_start {
                    return Err(ScopedInviteLinkError::InvalidEncoding);
                }
                let mut endpoint_bytes = [0_u8; IrohEndpointId::BYTE_LEN];
                endpoint_bytes.copy_from_slice(&binary[room_id_end..hint_end]);
                let hint = ScopedInviteEndpointHint {
                    iroh_endpoint_id: IrohEndpointId::from_bytes(endpoint_bytes),
                };
                (Some(hint), hint_end)
            }
            _ => return Err(ScopedInviteLinkError::InvalidEncoding),
        };

        let descriptor_bytes = &binary[descriptor_start..checksum_start];
        let decoded = decode_descriptor::<SignedRoomScopedOperation>(descriptor_bytes);
        let invite_operation = decoded.map_err(|_| ScopedInviteLinkError::InvalidDescriptor)?;

        let ticket = ScopedInviteTicket {
            room_id,
            invite_operation,
            issuer_endpoint_hint,
        };
        Self::from_ticket(ticket)
    }

    pub fn into_text(self) -> Result<String, ScopedInviteLinkError> {
        self.encode_text()
    }

    #[must_use]
    pub fn room_id(&self) -> RoomId {
        self.ticket.room_id
    }

    #[must_use]
    pub fn issuer_endpoint_hint(&self) -> Option<ScopedInviteEndpointHint> {
        self.ticket.issuer_endpoint_hint
    }

    /// Recovers the wrapped ticket, e.g. to hand to
    /// `join::establish_and_join_scoped_session`.
    pub fn into_ticket(self) -> ScopedInviteTicket {
        self.ticket
    }

    /// Wraps an already-issued ticket (see `ScopedRoomUseCases::invite`),
    /// rejecting one whose `room_id` disagrees with what its own
    /// `invite_operation` binds. Does not verify the operation's signature;
    /// see this module's doc comment for that boundary.
    pub fn from_ticket(ticket: ScopedInviteTicket) -> Result<Self, ScopedInviteLinkError> {
        if ticket.invite_operation.unsigned.id_body.scope.room_id != ticket.room_id {
            return Err(ScopedInviteLinkError::RoomIdMismatch);
        }
        let link = Self { ticket };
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
        let descriptor = encode_descriptor(&self.ticket.invite_operation)?;
        let hint = self.ticket.issuer_endpoint_hint;
        let (hint_tag, hint_len) = match hint {
            Some(_) => (HINT_PRESENT_TAG, IrohEndpointId::BYTE_LEN),
            None => (HINT_ABSENT_TAG, 0),
        };

        let capacity = 2 + RoomId::BYTE_LEN + hint_len + descriptor.len() + CHECKSUM_BYTES;
        let mut binary = Zeroizing::new(Vec::with_capacity(capacity));
        binary.push(SCOPED_INVITE_LINK_VERSION);
        binary.push(hint_tag);
        binary.extend_from_slice(self.ticket.room_id.as_bytes());
        if let Some(hint) = hint {
            binary.extend_from_slice(hint.iroh_endpoint_id.as_bytes());
        }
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
        let has_hint = self.issuer_endpoint_hint().is_some();
        formatter
            .debug_struct("ScopedInviteLink")
            .field("room_id", &self.room_id())
            .field("has_issuer_endpoint_hint", &has_hint)
            .finish_non_exhaustive()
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
    #[error("Scoped invite link operation is invalid")]
    InvalidDescriptor,
    #[error("Scoped invite link room id does not match the invite operation")]
    RoomIdMismatch,
    #[error("Scoped invite link exceeds the visible character limit")]
    OutputTooLong,
}

#[cfg(test)]
mod tests {
    use hub_core::ids::AccountId;
    use std::sync::Arc;

    use hub_crypto::{DeviceKeyBundle, VaultPassword};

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

    /// Creates a Space and issues one real invite ticket through
    /// `ScopedRoomUseCases::invite`, the way `scoped_room::join_tests`
    /// obtains one, rather than hand-building a `SignedRoomScopedOperation`
    /// here (its shape invariants are the reducer's to own, not this
    /// codec's to reconstruct).
    fn issued_ticket(password: &str) -> ScopedInviteTicket {
        let owner = TestAccount::create(password);
        let space = owner
            .app
            .scoped_rooms()
            .create_space(owner.device(), "Space", 1_000)
            .expect("create space");
        let target_account_id = AccountId::from_bytes([0x24; 32]);
        owner
            .app
            .scoped_rooms()
            .invite(owner.device(), space.room_id, target_account_id, 1_010)
            .expect("invite target")
    }

    #[test]
    fn ticket_with_endpoint_hint_round_trips_as_canonical_text() {
        let ticket = issued_ticket("s17-hint-present-1");
        assert!(ticket.issuer_endpoint_hint.is_some());
        let room_id = ticket.room_id;
        let hint = ticket.issuer_endpoint_hint;
        let expected = ticket.clone();

        let link = ScopedInviteLink::from_ticket(ticket).expect("wrap ticket");
        let debug = format!("{link:?}");
        let encoded = link.into_text().expect("encode text");
        assert!(encoded.starts_with(SCOPED_INVITE_LINK_PREFIX));

        let parsed = ScopedInviteLink::parse(&encoded).expect("parse text");
        assert_eq!(parsed.room_id(), room_id);
        assert_eq!(parsed.issuer_endpoint_hint(), hint);
        assert_eq!(format!("{parsed:?}"), debug);
        assert_eq!(parsed.into_ticket(), expected);
    }

    #[test]
    fn ticket_without_endpoint_hint_round_trips_as_canonical_text() {
        let ticket = ScopedInviteTicket {
            issuer_endpoint_hint: None,
            ..issued_ticket("s17-hint-absent-1")
        };
        let room_id = ticket.room_id;
        let expected = ticket.clone();

        let link = ScopedInviteLink::from_ticket(ticket).expect("wrap ticket");
        let encoded = link.into_text().expect("encode text");

        let parsed = ScopedInviteLink::parse(&encoded).expect("parse text");
        assert_eq!(parsed.room_id(), room_id);
        assert_eq!(parsed.issuer_endpoint_hint(), None);
        assert_eq!(parsed.into_ticket(), expected);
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

        assert_eq!(
            ScopedInviteLink::parse("hubinvite1:\u{015f}"),
            Err(ScopedInviteLinkError::NonAscii)
        );
        assert_eq!(
            ScopedInviteLink::parse("hubinvite2:AAAA"),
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

        // An unsupported version is rejected before the checksum is even
        // consulted, so it does not need recomputing here (mirrors
        // `room_join_link`'s own `bad_version` case).
        binary[0] = SCOPED_INVITE_LINK_VERSION + 1;
        let bad_version = format!(
            "{SCOPED_INVITE_LINK_PREFIX}{}",
            BASE64URL_NOPAD.encode(&binary)
        );
        assert_eq!(
            ScopedInviteLink::parse(&bad_version),
            Err(ScopedInviteLinkError::UnsupportedVersion)
        );
    }
}
