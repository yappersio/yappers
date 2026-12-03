//! Test round 1, T8: the carriers of a Space join preview. A device holding
//! an invite or join link asks the device the link names what it joins --
//! the Space's name, how many members it has and how many are online, who
//! invited, the invite's expiry and the Space's join policy -- before it
//! sends any join request, so a wrong entry is caught.
//!
//! The preview has its own ALPN, `/hub/room-scoped-preview/1`, apart from the
//! scoped room session: it runs before any handshake, since the asking device
//! is no member and needs no account authority exchanged to read a preview.
//! Holding the link is what authorizes it: a join link's request names the
//! link's unguessable room id, an invite link's also names the invite the
//! link carries. One bidirectional stream carries one
//! [`RoomJoinPreviewRequest`] and one [`RoomJoinPreviewResponse`], both in
//! frames of [`MessageType::RoomScoped`], and the link closes.
//!
//! Shape and bounds only. A decoded response proves nothing about the Space:
//! it is what the dialed device says, for display before a join, which
//! checks everything on its own.

use crate::wire::open_u16_registry;
use serde::{Deserialize, Serialize};

use crate::{
    codec::{
        CanonicalBody, CanonicalShapeError, ExtensionRegion, UnknownPart, WireBody, extensions,
        private,
    },
    domain::ProfileDisplayName,
    ids::{RoomId, RoomOperationId},
    message::MessageType,
    room::RoomName,
    room_permissions::RoomHistoryEntitlement,
    room_scoped_control::RoomScopedJoinPolicy,
    wire::WireVersion,
};

pub use crate::ALPN_ROOM_SCOPED_PREVIEW as ROOM_JOIN_PREVIEW_ALPN;

/// The largest encoded [`RoomJoinPreviewRequest`]: its version, room id and
/// optional invite id come to 68 bytes.
pub const ROOM_JOIN_PREVIEW_REQUEST_BYTES: usize = 128 + crate::limits::SMALL_EXTENSION_BYTES;
/// The largest encoded [`RoomJoinPreviewResponse`]: a Space name and an
/// inviter name at their bounds, two counts, a policy and an expiry come to
/// under 300 bytes, plus the preview's and the response's own regions.
pub const ROOM_JOIN_PREVIEW_RESPONSE_BYTES: usize = 512 + 2 * crate::limits::SMALL_EXTENSION_BYTES;

/// What a link holder asks the device its link names.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomJoinPreviewRequest {
    pub version: WireVersion,
    pub room_id: RoomId,
    /// The invite an invite link carries; `None` for a join link.
    pub invite_operation_id: Option<RoomOperationId>,
    pub ext: crate::codec::OpaqueExtensions,
}

impl RoomJoinPreviewRequest {
    pub fn validate_shape(&self) -> Result<(), RoomJoinPreviewShapeError> {
        if self.room_id.as_bytes() == &[0; 32] {
            return Err(RoomJoinPreviewShapeError::ZeroRoomId);
        }
        if self
            .invite_operation_id
            .is_some_and(|operation_id| operation_id.as_bytes() == &[0; 32])
        {
            return Err(RoomJoinPreviewShapeError::ZeroInviteId);
        }
        Ok(())
    }
}

open_u16_registry!(
    /// A preview's answer: `OPEN` (the link can join, the response carries the preview),
    /// `EXPIRED` (the invite expired), `REVOKED` (the invite was cancelled or no longer lets its
    /// target join; or, for a join link, the Space's policy accepts no requests, or the device's
    /// account is no member any more), `UNKNOWN` (the device holds no such Space, or no such
    /// invite in it), `BUSY` (the device answers no more previews to this asker for a while) or
    /// `ACCEPTED` (the invite's target joined through it already). Open: a response naming a
    /// status this build does not know is unknown, an answer only a newer build reads.
    RoomJoinPreviewStatus {
        OPEN = 1,
        EXPIRED = 2,
        REVOKED = 3,
        UNKNOWN = 4,
        BUSY = 5,
        ACCEPTED = 6,
    }
);

extensions! {
    /// A preview card's own region (P-FORWARD-COMPAT): a later build may add
    /// fields here without changing the response carrier.
    pub struct RoomJoinPreviewExt {
        /// The history a member joining under this answer reads (ADR 0055
        /// slice S35): every epoch the channel retains (`ALL_RETAINED`) or
        /// only what follows its grant (`FROM_GRANT`). Even field 2 is
        /// ignorable: an older requester keeps the bytes and shows the
        /// history line, as it does when the field is absent. A code this
        /// build does not know reads as absent too.
        2 => history_policy: RoomHistoryEntitlement,
    }
}

/// What an open link joins, as the answering device sees it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomJoinPreview {
    pub space_name: RoomName,
    pub member_count: u32,
    /// Members the answering device sees online, when it reads presence.
    pub online_count: Option<u32>,
    /// The display name of the account that issued the invite, or, for a
    /// join link, of the answering device's own account, when known.
    pub inviter_name: Option<ProfileDisplayName>,
    pub join_policy: RoomScopedJoinPolicy,
    /// When an invite link's invite expires; `None` for a join link.
    pub invite_expires_at_ms: Option<u64>,
    /// A preview card's own region: a later build may add fields here without
    /// changing the response carrier.
    pub ext: RoomJoinPreviewExt,
}

impl RoomJoinPreview {
    pub fn validate_shape(&self) -> Result<(), RoomJoinPreviewShapeError> {
        if self.member_count == 0 {
            return Err(RoomJoinPreviewShapeError::NoMembers);
        }
        // The policy code is open in governance (P-FORWARD-COMPAT); a
        // preview answers in this build's terms only.
        if !self.join_policy.is_known() {
            return Err(RoomJoinPreviewShapeError::UnknownJoinPolicy(
                self.join_policy.code(),
            ));
        }
        if self
            .online_count
            .is_some_and(|online| online > self.member_count)
        {
            return Err(RoomJoinPreviewShapeError::OnlineOverMembers);
        }
        if self
            .inviter_name
            .as_ref()
            .is_some_and(ProfileDisplayName::is_empty)
        {
            return Err(RoomJoinPreviewShapeError::EmptyInviterName);
        }
        if let Some(critical) = self.ext.unknown_critical() {
            return Err(RoomJoinPreviewShapeError::UnknownExtension(critical));
        }
        Ok(())
    }
}

/// The answer to one [`RoomJoinPreviewRequest`]: `preview` is present
/// exactly when `status` is [`RoomJoinPreviewStatus::OPEN`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomJoinPreviewResponse {
    pub version: WireVersion,
    pub status: RoomJoinPreviewStatus,
    pub preview: Option<RoomJoinPreview>,
    pub ext: crate::codec::OpaqueExtensions,
}

impl RoomJoinPreviewResponse {
    /// A response carrying no preview: any status but
    /// [`RoomJoinPreviewStatus::OPEN`].
    #[must_use]
    pub const fn closed(status: RoomJoinPreviewStatus) -> Self {
        Self {
            ext: crate::codec::OpaqueExtensions::empty(),
            version: WireVersion::new(),
            status,
            preview: None,
        }
    }

    /// An [`RoomJoinPreviewStatus::OPEN`] response carrying `preview`.
    #[must_use]
    pub const fn open(preview: RoomJoinPreview) -> Self {
        Self {
            ext: crate::codec::OpaqueExtensions::empty(),
            version: WireVersion::new(),
            status: RoomJoinPreviewStatus::OPEN,
            preview: Some(preview),
        }
    }

    pub fn validate_shape(&self) -> Result<(), RoomJoinPreviewShapeError> {
        match (&self.preview, self.status == RoomJoinPreviewStatus::OPEN) {
            (Some(preview), true) => preview.validate_shape(),
            (None, false) => Ok(()),
            _ => Err(RoomJoinPreviewShapeError::PreviewStatusMismatch),
        }
    }
}

impl private::Sealed for RoomJoinPreviewRequest {}
impl CanonicalBody for RoomJoinPreviewRequest {
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    const BODY_NAME: &'static str = "room-join-preview-request-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = ROOM_JOIN_PREVIEW_REQUEST_BYTES;

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        RoomJoinPreviewRequest::validate_shape(self)
            .map_err(|_| CanonicalShapeError::new("invalid room join preview request"))
    }
}

impl private::Sealed for RoomJoinPreviewResponse {}
impl CanonicalBody for RoomJoinPreviewResponse {
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    const BODY_NAME: &'static str = "room-join-preview-response-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = ROOM_JOIN_PREVIEW_RESPONSE_BYTES;

    /// The preview's own region is held to its cap, and a critical field
    /// this build does not know in it makes the preview unknown.
    fn validate_nested_regions(&self) -> Result<(), crate::codec::CanonicalWireError> {
        match &self.preview {
            Some(preview) => crate::codec::validate_nested_region(
                &preview.ext,
                crate::limits::SMALL_EXTENSION_BYTES,
                "room-join-preview-v1",
            ),
            None => Ok(()),
        }
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if !self.status.is_known() {
            return Err(CanonicalShapeError::unknown(self.status.code()));
        }
        RoomJoinPreviewResponse::validate_shape(self).map_err(|error| match error {
            RoomJoinPreviewShapeError::UnknownJoinPolicy(code) => {
                CanonicalShapeError::unknown(code)
            }
            RoomJoinPreviewShapeError::UnknownExtension(field) => {
                CanonicalShapeError::from_unknown(UnknownPart::CriticalField(field))
            }
            _ => CanonicalShapeError::new("invalid room join preview response"),
        })
    }
}

impl WireBody for RoomJoinPreviewRequest {
    const MESSAGE_TYPE: MessageType = MessageType::RoomScoped;
}

impl WireBody for RoomJoinPreviewResponse {
    const MESSAGE_TYPE: MessageType = MessageType::RoomScoped;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoomJoinPreviewShapeError {
    #[error("room join preview room id must not be zero")]
    ZeroRoomId,
    #[error("room join preview invite id must not be zero")]
    ZeroInviteId,
    #[error("room join preview must count at least one member")]
    NoMembers,
    #[error("room join preview join policy {0} is unknown")]
    UnknownJoinPolicy(u16),
    #[error("room join preview counts more members online than it has")]
    OnlineOverMembers,
    #[error("room join preview inviter name must not be empty")]
    EmptyInviterName,
    #[error("room join preview carries critical extension field {0} this build does not know")]
    UnknownExtension(u16),
    #[error("room join preview carries a preview exactly when it is open")]
    PreviewStatusMismatch,
}

#[cfg(test)]
mod tests {
    use serde::{Deserialize, Serialize};

    use crate::codec::{CanonicalWireError, decode_canonical_body};
    use crate::region_growth::encode_canonical_body;

    use super::*;

    const GOLDEN: &str = include_str!("../../../testdata/wire-v1/room-join-preview-vectors.txt");

    fn request(invite: Option<u8>) -> RoomJoinPreviewRequest {
        RoomJoinPreviewRequest {
            ext: Default::default(),
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([0x11; 32]),
            invite_operation_id: invite.map(|byte| RoomOperationId::from_bytes([byte; 32])),
        }
    }

    fn preview() -> RoomJoinPreview {
        RoomJoinPreview {
            space_name: RoomName::new("Book club".to_owned()).unwrap(),
            member_count: 12,
            online_count: Some(3),
            inviter_name: Some(ProfileDisplayName::new("Ada".to_owned()).unwrap()),
            join_policy: RoomScopedJoinPolicy::APPROVAL,
            invite_expires_at_ms: Some(1_800_000_000_000),
            ext: RoomJoinPreviewExt {
                history_policy: Some(RoomHistoryEntitlement::FROM_GRANT),
                ..Default::default()
            },
        }
    }

    fn with_history(history: Option<RoomHistoryEntitlement>) -> RoomJoinPreviewResponse {
        RoomJoinPreviewResponse::open(RoomJoinPreview {
            ext: RoomJoinPreviewExt {
                history_policy: history,
                ..Default::default()
            },
            ..preview()
        })
    }

    fn hex(text: &str) -> Vec<u8> {
        let text = text.trim();
        (0..text.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
            .collect()
    }

    fn vectors() -> Vec<(&'static str, Vec<u8>)> {
        let unknown = postcard::from_bytes::<RoomHistoryEntitlement>(&[3])
            .expect("a future policy code decodes as its value");
        vec![
            (
                "response-with-from-grant",
                encode_canonical_body(&with_history(Some(RoomHistoryEntitlement::FROM_GRANT)))
                    .unwrap(),
            ),
            (
                "response-with-all-retained",
                encode_canonical_body(&with_history(Some(RoomHistoryEntitlement::ALL_RETAINED)))
                    .unwrap(),
            ),
            (
                "response-without-history",
                encode_canonical_body(&with_history(None)).unwrap(),
            ),
            (
                "response-with-unknown-history",
                encode_canonical_body(&with_history(Some(unknown))).unwrap(),
            ),
        ]
    }

    #[test]
    fn request_and_response_round_trip_canonically() {
        for request in [request(None), request(Some(0x22))] {
            let encoded = encode_canonical_body(&request).expect("encode request");
            assert!(encoded.len() <= ROOM_JOIN_PREVIEW_REQUEST_BYTES);
            let decoded: RoomJoinPreviewRequest =
                decode_canonical_body(&encoded).expect("decode request");
            assert_eq!(decoded, request);
        }

        let longest = RoomJoinPreview {
            space_name: RoomName::new("n".repeat(crate::limits::ROOM_NAME_BYTES)).unwrap(),
            inviter_name: Some(
                ProfileDisplayName::new("d".repeat(crate::limits::DISPLAY_NAME_BYTES)).unwrap(),
            ),
            online_count: Some(u32::MAX),
            member_count: u32::MAX,
            invite_expires_at_ms: Some(u64::MAX),
            ..preview()
        };
        for response in [
            RoomJoinPreviewResponse::open(preview()),
            RoomJoinPreviewResponse::open(longest),
            RoomJoinPreviewResponse::closed(RoomJoinPreviewStatus::REVOKED),
            RoomJoinPreviewResponse::closed(RoomJoinPreviewStatus::BUSY),
        ] {
            let encoded = encode_canonical_body(&response).expect("encode response");
            assert!(encoded.len() <= ROOM_JOIN_PREVIEW_RESPONSE_BYTES);
            let decoded: RoomJoinPreviewResponse =
                decode_canonical_body(&encoded).expect("decode response");
            assert_eq!(decoded, response);
        }
    }

    /// The checked-in bytes pin the history field's presence, absence and
    /// unknown code. Regenerate through `print_join_preview_vectors`.
    #[test]
    fn join_preview_response_vectors_are_exact() {
        let expected: std::collections::BTreeMap<&str, Vec<u8>> = GOLDEN
            .lines()
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .map(|line| {
                let (name, value) = line.split_once('=').expect("golden NAME=HEX line");
                (name, hex(value))
            })
            .collect();
        let actual = vectors();
        assert_eq!(expected.len(), actual.len(), "golden vector count changed");
        for (name, bytes) in actual {
            assert_eq!(
                expected.get(name).unwrap(),
                &bytes,
                "vector changed: {name}"
            );
            let decoded: RoomJoinPreviewResponse =
                decode_canonical_body(&bytes).expect("a golden response decodes");
            assert_eq!(
                encode_canonical_body(&decoded).unwrap(),
                bytes,
                "golden vector re-encodes: {name}"
            );
        }
    }

    #[test]
    #[ignore = "manual golden fixture regeneration"]
    fn print_join_preview_vectors() {
        let mut output = String::from("# Hub room join preview response vectors.\n");
        for (name, bytes) in vectors() {
            output.push_str(name);
            output.push('=');
            for byte in bytes {
                output.push_str(&format!("{byte:02x}"));
            }
            output.push('\n');
        }
        if let Some(path) = std::env::var_os("HUB_GOLDEN_OUTPUT") {
            std::fs::write(path, output).expect("write requested golden output");
        } else {
            print!("{output}");
        }
    }

    /// P-FORWARD-COMPAT: an older response decoder has no field 2. It keeps
    /// those bytes in its opaque region and shows the history line, as it did
    /// before the field existed.
    #[test]
    fn an_older_decoder_ignores_the_history_field() {
        #[derive(Serialize, Deserialize)]
        struct OlderPreview {
            space_name: RoomName,
            member_count: u32,
            online_count: Option<u32>,
            inviter_name: Option<ProfileDisplayName>,
            join_policy: RoomScopedJoinPolicy,
            invite_expires_at_ms: Option<u64>,
            ext: crate::codec::OpaqueExtensions,
        }

        #[derive(Serialize, Deserialize)]
        struct OlderResponse {
            version: WireVersion,
            status: RoomJoinPreviewStatus,
            preview: Option<OlderPreview>,
            ext: crate::codec::OpaqueExtensions,
        }

        let bytes = encode_canonical_body(&with_history(Some(RoomHistoryEntitlement::FROM_GRANT)))
            .expect("encode the newer response");
        // An old canonical decode retries a body that ends after a nested
        // region with the top-level region byte it never wrote.
        let mut as_older_wire = bytes.clone();
        as_older_wire.push(0);
        let older: OlderResponse =
            postcard::from_bytes(&as_older_wire).expect("an older decoder reads the body");
        let preview = older
            .preview
            .as_ref()
            .expect("the older response carries its preview");
        let kept: Vec<(u16, Vec<u8>)> = preview
            .ext
            .unknown
            .iter()
            .map(|(field, value)| (field, value.to_vec()))
            .collect();
        assert_eq!(
            kept,
            vec![(
                2,
                postcard::to_allocvec(&RoomHistoryEntitlement::FROM_GRANT).unwrap()
            )],
            "the older decoder keeps field 2 verbatim"
        );
        assert_eq!(
            postcard::to_allocvec(&older).expect("re-encode as the older build"),
            as_older_wire,
            "the older decoder gives the field back unchanged"
        );
    }

    /// An unknown history code is informational only: like an absent field it
    /// leaves the request to show the history line, never makes the preview
    /// malformed.
    #[test]
    fn an_unknown_history_code_reads_as_absent() {
        let unknown = postcard::from_bytes::<RoomHistoryEntitlement>(&[3])
            .expect("a future policy code decodes as its value");
        let response = with_history(Some(unknown));
        let bytes = encode_canonical_body(&response).expect("an even field stays ignorable");
        let decoded: RoomJoinPreviewResponse =
            decode_canonical_body(&bytes).expect("the response stays readable");
        let history = decoded.preview.expect("the preview").ext.history_policy;
        assert_eq!(history.map(RoomHistoryEntitlement::code), Some(3));
        assert!(history.is_some_and(|history| !history.is_known()));
    }

    #[test]
    fn a_preview_region_over_its_cap_is_refused() {
        let mut oversized = preview();
        oversized
            .ext
            .unknown
            .push(4, vec![0; crate::limits::SMALL_EXTENSION_BYTES]);
        let response = RoomJoinPreviewResponse::open(oversized);
        assert!(matches!(
            encode_canonical_body(&response),
            Err(CanonicalWireError::ExtensionTooLarge { .. })
        ));
    }

    #[test]
    fn shapes_outside_the_carrier_rules_are_refused() {
        let zero_room = RoomJoinPreviewRequest {
            room_id: RoomId::from_bytes([0; 32]),
            ..request(None)
        };
        assert_eq!(
            zero_room.validate_shape(),
            Err(RoomJoinPreviewShapeError::ZeroRoomId)
        );
        assert_eq!(
            request(Some(0)).validate_shape(),
            Err(RoomJoinPreviewShapeError::ZeroInviteId)
        );

        let open_without_preview = RoomJoinPreviewResponse::closed(RoomJoinPreviewStatus::OPEN);
        let revoked_with_preview = RoomJoinPreviewResponse {
            status: RoomJoinPreviewStatus::REVOKED,
            ..RoomJoinPreviewResponse::open(preview())
        };
        for response in [open_without_preview, revoked_with_preview] {
            assert_eq!(
                response.validate_shape(),
                Err(RoomJoinPreviewShapeError::PreviewStatusMismatch)
            );
            assert!(encode_canonical_body(&response).is_err());
        }

        let crowded = RoomJoinPreview {
            online_count: Some(13),
            ..preview()
        };
        assert_eq!(
            crowded.validate_shape(),
            Err(RoomJoinPreviewShapeError::OnlineOverMembers)
        );
        let empty = RoomJoinPreview {
            member_count: 0,
            online_count: None,
            ..preview()
        };
        assert_eq!(
            empty.validate_shape(),
            Err(RoomJoinPreviewShapeError::NoMembers)
        );
        // An unnamed group answers with an empty name; the reader shows a fallback.
        let unnamed = RoomJoinPreview {
            space_name: RoomName::new(String::new()).unwrap(),
            ..preview()
        };
        assert_eq!(unnamed.validate_shape(), Ok(()));
    }

    /// FC-14: an unknown join policy in a preview is a newer format, not a malformed response.
    #[test]
    fn a_newer_join_policy_is_unknown_not_malformed() {
        let response = RoomJoinPreviewResponse::open(RoomJoinPreview {
            join_policy: postcard::from_bytes::<RoomScopedJoinPolicy>(&[6])
                .expect("a future policy code decodes as its value"),
            ..preview()
        });
        let bytes = crate::codec::encode_canonical_body_preserving_unknown(&response)
            .expect("a future response keeps its canonical bytes");
        assert!(matches!(
            decode_canonical_body::<RoomJoinPreviewResponse>(&bytes),
            Err(crate::codec::CanonicalWireError::Unknown(
                crate::codec::UnknownPart::Kind(6)
            ))
        ));
    }

    #[test]
    fn a_newer_status_is_unknown_and_a_known_one_keeps_its_shape() {
        assert!(!RoomJoinPreviewStatus::from_code(7).unwrap().is_known());
        let busy = RoomJoinPreviewResponse::closed(RoomJoinPreviewStatus::BUSY);
        let mut encoded = encode_canonical_body(&busy).expect("encode response");
        // The version is one byte and the status the next; 7 is no status this build knows.
        encoded[1] = 7;
        assert!(matches!(
            decode_canonical_body::<RoomJoinPreviewResponse>(&encoded),
            Err(crate::codec::CanonicalWireError::Unknown(
                crate::codec::UnknownPart::Kind(7)
            ))
        ));
        // OPEN without its preview stays malformed.
        encoded[1] = 1;
        assert!(matches!(
            decode_canonical_body::<RoomJoinPreviewResponse>(&encoded),
            Err(crate::codec::CanonicalWireError::InvalidShape { .. })
        ));
    }
}
