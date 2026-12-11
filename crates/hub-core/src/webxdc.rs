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
    codec::{CanonicalBody, CanonicalShapeError, CanonicalWireError, ExtensionRegion, private},
    ids::{AccountId, ContentId, DeviceId, RoomChannelId, RoomId},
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
///
/// bound: object -- the size of one item; nothing accumulates.
pub const WEBXDC_MAX_UPDATE_BYTES: usize = 16_000;

/// The bound of one update's summary line.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const WEBXDC_MAX_SUMMARY_BYTES: usize = 4_000;

/// The most causal entries one update carries, one per author device.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const WEBXDC_MAX_SEEN: usize = 64;

/// The longest manifest name an instance message carries.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const WEBXDC_MAX_MANIFEST_NAME_BYTES: usize = 80;

/// The most stored updates one read of an instance returns.
pub const WEBXDC_UPDATE_PAGE: usize = 2_000;

/// The share of one author device in one instance (YI-2): the logical bytes of its live updates
/// a host keeps, counted from the signed bodies alone, so every device judges the same. One
/// author can never fill an instance for anyone else: past its share only its own later updates
/// are refused. The share is of live state, not of a lifetime: a checkpoint
/// ([`WEBXDC_UPDATE_EXT_CHECKPOINT`]) releases every earlier update of its author device, so a
/// device that checkpoints its state never runs out. Of the updates of one author device that
/// name its newest checkpoint, a host keeps the longest prefix in author sequence order that fits
/// the share.
pub const WEBXDC_UPDATE_BYTES_PER_AUTHOR_DEVICE: u64 = 32 * 1024 * 1024;

/// From this many bytes of its share in use, a host tells its person the Yapp is nearly full on
/// this device, before any update of it is refused: three quarters of the share.
pub const WEBXDC_UPDATE_SHARE_WARN_BYTES: u64 = WEBXDC_UPDATE_BYTES_PER_AUTHOR_DEVICE / 4 * 3;

/// Ext-region field 4 of a signed app update (P-FORWARD-COMPAT, `codec.rs`), a `u64`: the author
/// sequence of its author device's newest checkpoint in the instance, as of this update. Absent
/// while the device wrote none. An update whose own sequence it names is a checkpoint: its
/// payload, with the author device's updates after it, is the whole state the app needs from
/// that device. Every host keeps only the updates of an author device that name the newest
/// checkpoint any of them names; an update naming an older one, and every row of the device
/// before the newest checkpoint, is released and frees the device's share. The rule is a
/// function of the signed bodies alone, so every device keeps the same set in any arrival order.
/// Even, so a build that does not know it keeps every row, which is always safe.
pub const WEBXDC_UPDATE_EXT_CHECKPOINT: u16 = 4;

crate::codec::extensions! {
    /// The extension region of a [`DirectMessageAppUpdate`].
    pub struct WebxdcUpdateExtensions {
        /// [`WEBXDC_UPDATE_EXT_CHECKPOINT`].
        4 => checkpoint: u64,
    }
}

const _: () = assert!(
    WEBXDC_UPDATE_EXT_CHECKPOINT == 4,
    "the checkpoint is ext field 4"
);

/// HUNT-apps-6: a DM app's instance id is bound to its conversation: the
/// sender derives it from the two accounts and the instance salt, and every
/// reader checks it, so an id claimed in one DM can never name an app of
/// another DM, a channel or an app room.
#[must_use]
pub fn dm_instance_id(
    sender: AccountId,
    recipient: AccountId,
    salt: &WebxdcSalt,
) -> WebxdcInstanceId {
    let mut hasher = blake3::Hasher::new_derive_key("hub.webxdc-dm-instance.v1");
    hasher.update(sender.as_bytes());
    hasher.update(recipient.as_bytes());
    hasher.update(salt);
    truncate_instance(&hasher)
}

/// HUNT-apps-6: a text channel app's instance id, bound to its room, channel
/// and author the same way as [`dm_instance_id`].
#[must_use]
pub fn channel_instance_id(
    room_id: RoomId,
    channel_id: RoomChannelId,
    author: AccountId,
    salt: &WebxdcSalt,
) -> WebxdcInstanceId {
    let mut hasher = blake3::Hasher::new_derive_key("hub.webxdc-channel-instance.v1");
    hasher.update(room_id.as_bytes());
    hasher.update(channel_id.as_bytes());
    hasher.update(author.as_bytes());
    hasher.update(salt);
    truncate_instance(&hasher)
}

/// The instance id of an app room's `epoch`, the same on every member and in a
/// domain of its own (see [`dm_instance_id`]).
#[must_use]
pub fn app_room_instance_id(
    room_id: RoomId,
    channel_id: RoomChannelId,
    epoch: u32,
) -> WebxdcInstanceId {
    let mut hasher = blake3::Hasher::new_derive_key("yappers webxdc app room instance v1");
    hasher.update(room_id.as_bytes());
    hasher.update(channel_id.as_bytes());
    hasher.update(&epoch.to_be_bytes());
    truncate_instance(&hasher)
}

fn truncate_instance(hasher: &blake3::Hasher) -> WebxdcInstanceId {
    let mut instance = [0_u8; WEBXDC_INSTANCE_ID_BYTES];
    instance.copy_from_slice(&hasher.finalize().as_bytes()[..WEBXDC_INSTANCE_ID_BYTES]);
    instance
}

/// HUNT-apps-9: an app-supplied line (a manifest name, an update summary, a
/// pin name) as the host shows it: every control character becomes a space and
/// every invisible or direction-changing character is dropped
/// ([`crate::display_text::is_invisible_or_direction`]), so a name can never
/// reorder the host text around it.
#[must_use]
pub fn display_safe(text: &str) -> String {
    crate::display_text::display_safe(text)
}

/// The one app identity: BLAKE3-256 of the exact plaintext `.xdc` bytes. The
/// trust gate, an app room pin and the wire metadata all use this function.
#[must_use]
pub fn app_bundle_hash(bundle: &[u8]) -> [u8; 32] {
    *blake3::hash(bundle).as_bytes()
}

/// The one host API number: the catalog's `minApi`, the manifest's
/// `[yappers] min_api`, and `window.webxdc.yappers.api` all read this. It only
/// increases; a new capability or request method that apps may require bumps it.
pub const MINIAPP_HOST_API: u16 = 1;

/// An app instance id: random bytes, never all zero.
pub type WebxdcInstanceId = [u8; WEBXDC_INSTANCE_ID_BYTES];

/// An instance salt: random bytes, never all zero.
pub type WebxdcSalt = [u8; WEBXDC_SALT_BYTES];

/// The app metadata a DM that carries a `.xdc` names. It rides the DM body's
/// extension region in even field 4 (field 14 of a channel message), so an
/// older build ignores it and shows the bundle as a plain attachment.
/// `content_id` names which of the DM's files is the bundle.
///
/// Beside it ride the instance's mode and carried state (DM fields 6 and 8,
/// channel fields 16 and 18, `crate::webxdc_records`); every number is listed in
/// `docs/design/webxdc-extensions.md`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebxdcAppMeta {
    pub instance: WebxdcInstanceId,
    pub salt: WebxdcSalt,
    pub content_id: ContentId,
    pub manifest_name: BoundedString<WEBXDC_MAX_MANIFEST_NAME_BYTES>,
    /// The BLAKE3 hash of the bundle's `icon.png` or `icon.jpg`, absent when
    /// the bundle has no icon.
    pub icon_hash: Option<[u8; 32]>,
    /// BLAKE3 of the plaintext `.xdc` bytes: the same app content hash an app
    /// room pin names, so one app trusted here is trusted in every chat.
    pub bundle_hash: [u8; 32],
}

impl WebxdcAppMeta {
    pub fn validate_shape(&self) -> Result<(), WebxdcShapeError> {
        if all_zero(&self.instance)
            || all_zero(&self.salt)
            || all_zero(self.content_id.as_bytes())
            || self.manifest_name.as_str().chars().any(char::is_control)
            || self.icon_hash.is_some_and(|hash| all_zero(&hash))
            || all_zero(&self.bundle_hash)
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
/// packet or lane. `ext` field 4 names the author device's newest checkpoint
/// ([`WEBXDC_UPDATE_EXT_CHECKPOINT`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectMessageAppUpdate {
    pub version: WireVersion,
    pub instance: WebxdcInstanceId,
    pub serial: u64,
    pub payload: BoundedBytes<WEBXDC_MAX_UPDATE_BYTES>,
    pub summary: BoundedString<WEBXDC_MAX_SUMMARY_BYTES>,
    pub seen: BoundedVec<WebxdcSeen, WEBXDC_MAX_SEEN>,
    pub ext: WebxdcUpdateExtensions,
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
    /// `checkpoint` is the author device's newest checkpoint as of this update
    /// (`serial` itself makes it one), 0 while it wrote none.
    pub fn encode(
        instance: WebxdcInstanceId,
        serial: u64,
        payload: &[u8],
        summary: &str,
        seen: Vec<WebxdcSeen>,
        checkpoint: u64,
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
            ext: WebxdcUpdateExtensions {
                checkpoint: (checkpoint != 0).then_some(checkpoint),
                ..WebxdcUpdateExtensions::default()
            },
        };
        crate::codec::encode_canonical_body(&update)
    }

    /// The author device's newest checkpoint as of this update
    /// ([`WEBXDC_UPDATE_EXT_CHECKPOINT`]), 0 while it wrote none.
    #[must_use]
    pub fn checkpoint(&self) -> u64 {
        self.ext.checkpoint.unwrap_or(0)
    }

    pub fn validate_shape(&self) -> Result<(), WebxdcShapeError> {
        if all_zero(&self.instance)
            || self.serial == 0
            || std::str::from_utf8(self.payload.as_slice()).is_err()
            || self
                .ext
                .checkpoint
                .is_some_and(|checkpoint| checkpoint == 0 || checkpoint > self.serial)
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
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = WEBXDC_UPDATE_BODY_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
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
