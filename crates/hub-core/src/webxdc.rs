//! Mini app (webxdc) state on a direct-message conversation (note 33, S3).
//!
//! An app instance is one ordinary DM that carries its `.xdc` bundle as a file.
//! The DM's body extension region names the instance (a random 16-byte id), the
//! instance's random 32-byte salt -- every member derives the same per-instance
//! addresses from it -- and the bundle's manifest name and icon hash. The field
//! number is even, so a build that does not know it keeps the body as a DM with
//! a plain attachment (P-FORWARD-COMPAT).
//!
//! Every state update is one [`DirectMessageAppUpdate`] in a DM packet of
//! content type [`WEBXDC_UPDATE_CONTENT_TYPE`], and the same body is the
//! `APP_UPDATE` row of the DM history log, so the author's own devices receive
//! it too (P-SIBLING-MAILBOX-CARRIER). The body carries the author's per-device
//! sequence and the causal set the author had seen; the receiving host verifies
//! the author from the packet or lane signature and exposes per-instance keyed
//! digests, never raw ids, to the app.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, ExtensionRegion, OpaqueExtensions,
        private,
    },
    ids::{AccountId, ContentId, DeviceId},
    limits::FRAME_EXTENSION_BYTES,
    wire::WireVersion,
};

/// The length of an app instance's random id.
pub const WEBXDC_INSTANCE_ID_BYTES: usize = 16;

/// The length of an app instance's random salt, which every member holds.
pub const WEBXDC_SALT_BYTES: usize = 32;

/// The friend-packet content type of one state update. Hyphenated like an
/// edit's type: a build that does not know it parks the packet and shows no
/// conversation row.
pub const WEBXDC_UPDATE_CONTENT_TYPE: &str = "application/vnd.hub.direct-message-app-update.v1";

/// The bound of one update's JSON payload, the standard `sendUpdateMaxSize`.
pub const WEBXDC_MAX_UPDATE_BYTES: usize = 16_000;

/// The bound of one update's summary line.
pub const WEBXDC_MAX_SUMMARY_BYTES: usize = 4_000;

/// The most causal entries one update carries, one per author device.
pub const WEBXDC_MAX_SEEN: usize = 64;

/// The longest manifest name an instance message carries.
pub const WEBXDC_MAX_MANIFEST_NAME_BYTES: usize = 80;

/// The flood bound one instance's stored updates keep: at most this many
/// updates and this many bytes of payload, summary and causal entries
/// together. It is the same on every member and is applied at admission, so a
/// modified sender cannot grow another member's store past it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WebxdcUpdateLimit {
    pub updates: usize,
    pub bytes: usize,
}

pub const WEBXDC_INSTANCE_UPDATE_LIMIT: WebxdcUpdateLimit = WebxdcUpdateLimit {
    updates: 2_000,
    bytes: 32 * 1024 * 1024,
};

/// An app instance id: random bytes, never all zero.
pub type WebxdcInstanceId = [u8; WEBXDC_INSTANCE_ID_BYTES];

/// An instance salt: random bytes, never all zero.
pub type WebxdcSalt = [u8; WEBXDC_SALT_BYTES];

/// The app metadata a DM that carries a `.xdc` names. It rides the DM body's
/// extension region in even field 4 (field 14 of a channel message), so an
/// older build ignores it and shows the bundle as a plain attachment.
/// `content_id` names which of the DM's files is the bundle.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebxdcAppMeta {
    pub instance: WebxdcInstanceId,
    pub salt: WebxdcSalt,
    pub content_id: ContentId,
    pub manifest_name: BoundedString<WEBXDC_MAX_MANIFEST_NAME_BYTES>,
    /// The BLAKE3 hash of the bundle's `icon.png` or `icon.jpg`, absent when
    /// the bundle has no icon.
    pub icon_hash: Option<[u8; 32]>,
}

impl WebxdcAppMeta {
    pub fn validate_shape(&self) -> Result<(), WebxdcShapeError> {
        if all_zero(&self.instance)
            || all_zero(&self.salt)
            || all_zero(self.content_id.as_bytes())
            || self.manifest_name.as_str().chars().any(char::is_control)
            || self.icon_hash.is_some_and(|hash| all_zero(&hash))
        {
            return Err(WebxdcShapeError::InvalidInstance);
        }
        Ok(())
    }
}

/// One causal predecessor: the newest update this author had seen from one
/// device of one account. Raw ids on the wire; the host maps them to the
/// instance's keyed addresses before an app sees them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebxdcSeen {
    pub account: AccountId,
    pub device: DeviceId,
    pub serial: u64,
}

impl WebxdcSeen {
    fn validate_shape(&self) -> Result<(), WebxdcShapeError> {
        if all_zero(self.account.as_bytes()) || all_zero(self.device.as_bytes()) || self.serial == 0
        {
            return Err(WebxdcShapeError::InvalidUpdate);
        }
        Ok(())
    }
}

/// One state update: the instance, the author's per-device sequence, the JSON
/// payload, the summary and the causal set the author had seen. The author
/// itself is never in the body; every receiver takes it from the signed
/// packet or lane.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectMessageAppUpdate {
    pub version: WireVersion,
    pub instance: WebxdcInstanceId,
    pub serial: u64,
    pub payload: BoundedBytes<WEBXDC_MAX_UPDATE_BYTES>,
    pub summary: BoundedString<WEBXDC_MAX_SUMMARY_BYTES>,
    pub seen: BoundedVec<WebxdcSeen, WEBXDC_MAX_SEEN>,
    pub ext: OpaqueExtensions,
}

/// One encoded [`DirectMessageAppUpdate`]'s exact worst case: `version` (1) +
/// instance (16) + serial (10) + payload (3 + 16,000) + summary (3 + 4,000) +
/// seen count (1) and its entries (64 * (32 + 32 + 10)) = 1 + 16 + 10 + 16,003
/// + 4,003 + 1 + 4,736 = 24,770, then the extension region.
pub const WEBXDC_UPDATE_BODY_BYTES: usize = 24_770 + FRAME_EXTENSION_BYTES;

/// In a group or Space text channel the same body is the plaintext of one
/// `APP_UPDATE` channel object, so it must fit one object.
const _: () = assert!(
    WEBXDC_UPDATE_BODY_BYTES <= crate::limits::CHANNEL_OBJECT_PLAINTEXT_BYTES,
    "a mini app update must fit one channel object"
);

impl DirectMessageAppUpdate {
    /// The canonical plaintext of an update. The payload must be UTF-8 JSON
    /// text; the caller validates it as JSON, this only refuses non-UTF-8.
    pub fn encode(
        instance: WebxdcInstanceId,
        serial: u64,
        payload: &[u8],
        summary: &str,
        seen: Vec<WebxdcSeen>,
    ) -> Result<Vec<u8>, CanonicalWireError> {
        let limit = |actual: usize, max: usize| CanonicalWireError::BodyTooLarge {
            body_name: <Self as CanonicalBody>::BODY_NAME,
            actual,
            max,
        };
        let update = Self {
            version: WireVersion::new(),
            instance,
            serial,
            payload: BoundedBytes::new(payload.to_vec())
                .map_err(|_| limit(payload.len(), WEBXDC_MAX_UPDATE_BYTES))?,
            summary: BoundedString::new(summary.to_owned())
                .map_err(|_| limit(summary.len(), WEBXDC_MAX_SUMMARY_BYTES))?,
            seen: BoundedVec::new(seen).map_err(|_| limit(0, WEBXDC_MAX_SEEN))?,
            ext: OpaqueExtensions::default(),
        };
        crate::codec::encode_canonical_body(&update)
    }

    pub fn validate_shape(&self) -> Result<(), WebxdcShapeError> {
        if all_zero(&self.instance)
            || self.serial == 0
            || std::str::from_utf8(self.payload.as_slice()).is_err()
        {
            return Err(WebxdcShapeError::InvalidUpdate);
        }
        let seen = self.seen.as_slice();
        for (index, entry) in seen.iter().enumerate() {
            entry.validate_shape()?;
            if seen[..index]
                .iter()
                .any(|earlier| earlier.account == entry.account && earlier.device == entry.device)
            {
                return Err(WebxdcShapeError::InvalidUpdate);
            }
        }
        Ok(())
    }
}

impl private::Sealed for DirectMessageAppUpdate {}
impl CanonicalBody for DirectMessageAppUpdate {
    const BODY_NAME: &'static str = "direct-message-app-update-v1";
    const MAX_BODY_BYTES: usize = WEBXDC_UPDATE_BODY_BYTES;
    const MAX_EXTENSION_BYTES: usize = FRAME_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_shape()
            .map_err(|_| CanonicalShapeError::new("invalid mini app update"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum WebxdcShapeError {
    #[error("mini app instance metadata names no instance, salt, bundle or name")]
    InvalidInstance,
    #[error("mini app update names no instance, sequence or causal entry")]
    InvalidUpdate,
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}
