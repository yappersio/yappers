//! Mini app instances and their updates (note 33, S3 and S5). One row per
//! instance names the message that carries it (a DM, or a group or Space text
//! channel message), the bundle it points at, the instance salt and the local
//! sequence counters; one row per accepted update keeps the verified author,
//! the payload, the summary and the causal set. The store is local: in a DM
//! the DM and the author's own history log are what sync between devices; in a
//! channel the updates are the channel's own lane objects, and this store holds
//! what this device materialized from them when the app was opened.
//!
//! Admission is a single write per update: dedupe by `(author, device,
//! sequence)` and the next local serial in arrival order. A duplicate is a
//! no-op; the same author sequence with another body is refused as a conflict.
//! Nothing here depends on arrival order or on which device judges (HUNT-apps-1
//! and 2): a friend's DM update keeps the pace of
//! sliding window of [`hub_core::webxdc_records::APP_UPDATE_PACE`] on its signed time, judged
//! in sequence order per author device, which its
//! author's host keeps too, and a channel's updates are whatever its lanes
//! admitted. An instance id must be the one its place derives (HUNT-apps-6), and
//! an unreadable row is quarantined on its own instead of stopping the app
//! (HUNT-apps-3 to 5).
//!
//! YI-2: there is no instance-wide byte gate. Each author device has its own share of
//! [`WEBXDC_UPDATE_BYTES_PER_AUTHOR_DEVICE`] logical bytes of live state in an instance,
//! counted from the signed body alone (`update_charge`). A checkpoint
//! ([`hub_core::webxdc::WEBXDC_UPDATE_EXT_CHECKPOINT`]) releases its author device's earlier
//! rows; of the device's updates that name its newest checkpoint a device keeps the longest
//! prefix in author sequence order that fits, so one member never fills an app for the others,
//! a member that checkpoints never runs out, and the kept set is a function of that author
//! device's delivered updates, never of arrival order (`admit_to_share_in_write`).

use hub_core::{
    direct_message::DirectMessageAttachment,
    ids::{
        AccountId, CiphertextBlobHash, ContentId, DeliveryId, DeviceId, RoomChannelId, RoomId,
        RoomOperationId,
    },
    limits::ALLOWED_CLOCK_SKEW_MS,
    webxdc::{
        WEBXDC_MAX_SEEN, WEBXDC_MAX_SUMMARY_BYTES, WEBXDC_MAX_UPDATE_BYTES,
        WEBXDC_UPDATE_BYTES_PER_AUTHOR_DEVICE, WEBXDC_UPDATE_PAGE, WebxdcInstanceId, WebxdcSalt,
        WebxdcSeen,
    },
};
use redb::{ReadableDatabase, ReadableTable};
use serde::{Deserialize, Serialize};

use crate::{Store, StoreError, schema};

mod local_data;
mod outgoing;
pub use local_data::{
    WEBXDC_STALE_AFTER_MS, WebxdcInstancePage, WebxdcLocalBytes, WebxdcLocalClear, WebxdcStaleSweep,
};
pub(crate) use outgoing::{
    SentTimes, owe_packet_in_write, owed_packets_in_write, remove_accepted_in_write,
    settle_owed_packet_in_write,
};
pub use outgoing::{
    WEBXDC_ACCEPTED_UPDATES_PER_INSTANCE, WebxdcAcceptedUpdate, WebxdcOwedPacket,
    WebxdcOwedPacketCursor, WebxdcOwedSetup, WebxdcSetupPlace, WebxdcWaitingUpdate,
};

/// Update rows carry the carry flag (compaction).
const ROW_VERSION: u8 = 1;
/// Instance rows carry the plaintext app hash and the instance's mode (Yapps 0.0.2).
const INSTANCE_ROW_VERSION: u8 = 1;
const INSTANCE_ID_BYTES: usize = hub_core::webxdc::WEBXDC_INSTANCE_ID_BYTES;
/// What one causal entry (account, device and sequence) counts against its author's share.
const SEEN_ENTRY_CHARGE: u64 = 80;
/// What one update counts against its author's share beyond its payload, summary and causal
/// set: the author, the sequence and the counters.
const UPDATE_BASE_CHARGE: u64 = 64;

/// What kind of chat an instance lives in: a DM, a group or Space text
/// channel (S5), or a Space app room (S6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebxdcContext {
    Dm,
    Channel,
    AppRoom,
}

impl WebxdcContext {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Dm => "dm",
            Self::Channel => "channel",
            Self::AppRoom => "room",
        }
    }
}

/// The message that carries an instance, which is where the instance lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WebxdcPlace {
    /// A direct conversation with `peer`; the DM `message_delivery_id`
    /// carries the bundle. Updates travel as friend packets.
    Dm {
        peer: AccountId,
        message_delivery_id: DeliveryId,
    },
    /// A group or Space text channel; the `MESSAGE_CREATED` operation
    /// `create_operation_id` carries the bundle. Updates are the channel's
    /// `APP_UPDATE` lane objects naming that create.
    Channel {
        room_id: RoomId,
        channel_id: RoomChannelId,
        create_operation_id: RoomOperationId,
        /// The `ATTACHMENT` origin of the bundle the create references.
        bundle_origin: RoomOperationId,
    },
    /// Webxdc S6: a Space app room (channel type 3) in one state epoch. Its
    /// updates are the room's `APP_UPDATE` lane objects naming `lane_id`,
    /// the epoch's lane key; the current pin names the bundle by
    /// `bundle_hash`, and the message `bundle_create` carries it as the
    /// `ATTACHMENT` `bundle_origin`.
    AppRoom {
        room_id: RoomId,
        channel_id: RoomChannelId,
        state_epoch: u32,
        lane_id: RoomOperationId,
        /// The `CHANNEL_APP_SET` this row follows.
        pin_operation_id: RoomOperationId,
        /// The pin's hash of the `.xdc` bytes; a bundle that does not match
        /// never runs.
        bundle_hash: [u8; 32],
        bundle_create: RoomOperationId,
        bundle_origin: RoomOperationId,
    },
}

/// Where a carried state blob is (compaction, Yapps contract 4.1 and 4.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WebxdcCarrySource {
    /// An attachment of the instance message itself (DM body ext 8, channel message ext 18).
    Attachment { content_id: ContentId },
    /// An attachment of the room message the app room pin names (pin ext 4).
    Message { message: RoomOperationId },
}

/// The state an instance starts from: a blob of `size` bytes whose BLAKE3 is `hash`. Until it
/// is `applied` -- inserted as the instance's first update -- the instance delivers nothing
/// and reports `waiting_for_state`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebxdcCarry {
    pub source: WebxdcCarrySource,
    pub hash: [u8; 32],
    pub size: u64,
    /// The account and device the carry update is authored as: the pin's author and the
    /// device that signed the pin, or the instance message's sender and device.
    pub author_account: AccountId,
    pub author_device: DeviceId,
    pub applied: bool,
}

/// An instance's mode as its place names it (Yapps contract section 1): the app room pin's
/// `mode`, or the instance message's `app_mode`; the carried state it starts from; and
/// whether this build can run it at all.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebxdcMode {
    /// The `hub_core::webxdc_records::AppMode` code: 0 is the shared-state app, the only one
    /// this build runs; any other is kept and shown as needing a newer Yappers.
    pub mode: u8,
    pub carry: Option<WebxdcCarry>,
    /// Y7 (review 5.10): the instance names a mode, or holds an update, this build cannot
    /// read. Its unknown updates stay queued; the host says the app needs a newer Yappers.
    pub needs_newer_app: bool,
}

impl WebxdcMode {
    /// The instance in mode `mode`, with no carried state yet.
    #[must_use]
    pub const fn of(mode: hub_core::webxdc_records::AppMode) -> Self {
        Self {
            mode: mode.code(),
            carry: None,
            needs_newer_app: false,
        }
    }

    #[must_use]
    pub const fn mode(&self) -> hub_core::webxdc_records::AppMode {
        hub_core::webxdc_records::AppMode::from_code(self.mode)
    }

    /// Whether the instance waits for its carried state before it delivers anything.
    #[must_use]
    pub const fn waiting_for_state(&self) -> bool {
        matches!(self.carry, Some(WebxdcCarry { applied: false, .. }))
    }
}

/// Where a "My Yapps" page stopped: the last activity row it read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WebxdcActivityCursor {
    pub at_ms: u64,
    pub instance: WebxdcInstanceId,
}

/// One instance of a "My Yapps" page with when it last moved: its newest update's arrival, else
/// its creation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebxdcRecentInstance {
    pub record: WebxdcInstance,
    pub last_activity_ms: u64,
}

/// One page of instances, newest activity first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebxdcRecentPage {
    pub rows: Vec<WebxdcRecentInstance>,
    /// The cursor of the next page; `None` once the account's instances are all read.
    pub next: Option<WebxdcActivityCursor>,
    /// How many index rows this call read: at most the scan budget.
    pub scanned: usize,
}

/// One mini app instance this device holds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebxdcInstance {
    pub account: AccountId,
    pub instance: WebxdcInstanceId,
    /// The account that sent the instance message.
    pub created_by: AccountId,
    /// The message that carries the instance.
    pub place: WebxdcPlace,
    pub salt: WebxdcSalt,
    pub manifest_name: String,
    pub icon_hash: Option<[u8; 32]>,
    /// BLAKE3 of the plaintext `.xdc` bytes: the trust key every chat shares.
    pub bundle_hash: [u8; 32],
    /// What this device knows of the bundle without holding its key: the DM
    /// body keeps the key sealed, and opening reads it from there.
    pub bundle: WebxdcBundleRef,
    /// The next author sequence this device sends for the instance.
    pub next_sequence: u64,
    /// The next local arrival serial.
    pub next_serial: u64,
    /// Updates judged and not kept: not JSON, past their author's pace, or quarantined as
    /// unreadable at rest.
    pub dropped_updates: u32,
    /// The newest local serial the open app view has received.
    pub last_seen_serial: u64,
    pub created_at_ms: u64,
    /// The instance's mode, carried state and readability (Yapps 0.0.2).
    pub mode: WebxdcMode,
}

impl WebxdcInstance {
    /// The instance id as the host's opaque handle: lowercase hex.
    #[must_use]
    pub fn instance_hex(&self) -> String {
        data_encoding::HEXLOWER.encode(&self.instance)
    }

    /// The kind of chat the instance lives in.
    #[must_use]
    pub const fn context(&self) -> WebxdcContext {
        match self.place {
            WebxdcPlace::Dm { .. } => WebxdcContext::Dm,
            WebxdcPlace::Channel { .. } => WebxdcContext::Channel,
            WebxdcPlace::AppRoom { .. } => WebxdcContext::AppRoom,
        }
    }

    /// The other account of a DM instance; `None` in a channel.
    #[must_use]
    pub const fn dm_peer(&self) -> Option<AccountId> {
        match self.place {
            WebxdcPlace::Dm { peer, .. } => Some(peer),
            WebxdcPlace::Channel { .. } | WebxdcPlace::AppRoom { .. } => None,
        }
    }

    /// The delivery id of a DM instance's message; `None` in a channel.
    #[must_use]
    pub const fn dm_delivery(&self) -> Option<DeliveryId> {
        match self.place {
            WebxdcPlace::Dm {
                message_delivery_id,
                ..
            } => Some(message_delivery_id),
            WebxdcPlace::Channel { .. } | WebxdcPlace::AppRoom { .. } => None,
        }
    }

    /// Whether `author` may write into this instance as this store judges it:
    /// in a DM only its two accounts; in a channel any author whose update
    /// the channel admitted with effect (the caller checks that first).
    fn admits_author(&self, author: AccountId) -> bool {
        match self.place {
            WebxdcPlace::Dm { peer, .. } => author == self.account || author == peer,
            WebxdcPlace::Channel { .. } | WebxdcPlace::AppRoom { .. } => true,
        }
    }

    /// Whether the instance's updates are channel lane objects (a text
    /// channel's app or an app room), never friend packets.
    #[must_use]
    pub const fn is_lane(&self) -> bool {
        matches!(
            self.place,
            WebxdcPlace::Channel { .. } | WebxdcPlace::AppRoom { .. }
        )
    }

    /// Forward behaviour (docs/design/webxdc-extensions.md): whether this build runs the
    /// instance. 0.0.2 runs only the shared-state mode; an instance in any other mode, or one
    /// naming a field or update this build cannot read (`needs_newer_app`), is kept with its
    /// updates and shows "needs a newer version" instead of running.
    #[must_use]
    pub const fn runs_in_this_build(&self) -> bool {
        !self.mode.needs_newer_app && self.mode.mode().is_supported()
    }

    /// HUNT-apps-6: whether the instance id is the one its place derives: a DM's from its
    /// two accounts and salt, a text channel app's from its room, channel, author and salt,
    /// an app room's from its room, channel and epoch. A row claiming another place's id is
    /// never written, so an id can never shadow an app of another place.
    #[must_use]
    pub fn is_bound_to_place(&self) -> bool {
        let derived = match self.place {
            WebxdcPlace::Dm { peer, .. } => {
                let recipient = if self.created_by == self.account {
                    peer
                } else if self.created_by == peer {
                    self.account
                } else {
                    return false;
                };
                hub_core::webxdc::dm_instance_id(self.created_by, recipient, &self.salt)
            }
            WebxdcPlace::Channel {
                room_id,
                channel_id,
                ..
            } => hub_core::webxdc::channel_instance_id(
                room_id,
                channel_id,
                self.created_by,
                &self.salt,
            ),
            WebxdcPlace::AppRoom {
                room_id,
                channel_id,
                state_epoch,
                ..
            } => hub_core::webxdc::app_room_instance_id(room_id, channel_id, state_epoch),
        };
        derived == self.instance
    }
}

/// A bundle's local reference: what the card shows and what opening needs to
/// find the DM's attachment. The content key stays in the sealed DM body, never
/// in this row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebxdcBundleRef {
    pub content_id: ContentId,
    pub ciphertext_blob_hash: CiphertextBlobHash,
    pub ciphertext_bytes: u64,
    pub plaintext_bytes: u64,
    pub file_name: String,
    pub media_type: String,
}

impl From<&DirectMessageAttachment> for WebxdcBundleRef {
    fn from(attachment: &DirectMessageAttachment) -> Self {
        Self {
            content_id: attachment.content_id,
            ciphertext_blob_hash: attachment.ciphertext_blob_hash,
            ciphertext_bytes: attachment.ciphertext_bytes,
            plaintext_bytes: attachment.plaintext_bytes,
            file_name: attachment.file_name.as_str().to_owned(),
            media_type: attachment.media_type.as_str().to_owned(),
        }
    }
}

/// One accepted update, as the host verified it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebxdcUpdate {
    pub local_serial: u64,
    pub author_account: AccountId,
    pub author_device: DeviceId,
    /// The author's per-device sequence; 0 only for the carry row.
    pub author_serial: u64,
    pub payload: Vec<u8>,
    pub summary: String,
    /// The causal predecessors the author claimed, exactly as signed (review 5.9: the
    /// author's claim, the same on every device whatever arrived first).
    pub seen: Vec<WebxdcSeen>,
    pub received_at_ms: u64,
    /// The instance's first update, its carried state (compaction): authored as the pin's or
    /// the instance message's author, with sequence 0.
    pub carry: bool,
    /// The author's signed time (Yapps lane 2): a friend's packet or lane time, or this
    /// device's clock for its own update. The DM history log carries it, so a copy is paced
    /// and block-checked on what the author signed.
    pub signed_at_ms: u64,
    /// The author device's newest checkpoint as of this update, as signed
    /// ([`hub_core::webxdc::WEBXDC_UPDATE_EXT_CHECKPOINT`]); 0 while it wrote none. Equal to
    /// `author_serial` for a checkpoint itself.
    pub checkpoint: u64,
}

impl WebxdcUpdate {
    /// Whether this update is a checkpoint of its author device.
    #[must_use]
    pub const fn is_checkpoint(&self) -> bool {
        self.checkpoint != 0 && self.checkpoint == self.author_serial
    }

    fn validate(&self) -> Result<(), WebxdcStateError> {
        if self.local_serial == 0
            || self.checkpoint > self.author_serial
            || (self.author_serial == 0) != self.carry
            || all_zero(self.author_account.as_bytes())
            || all_zero(self.author_device.as_bytes())
            || self.payload.len() as u64
                > if self.carry {
                    hub_core::webxdc_records::APP_CARRY_MAX_BYTES
                } else {
                    WEBXDC_MAX_UPDATE_BYTES as u64
                }
            || self.summary.len() > WEBXDC_MAX_SUMMARY_BYTES
            || self.seen.len() > WEBXDC_MAX_SEEN
        {
            return Err(WebxdcStateError::Corrupt("update row is out of bounds"));
        }
        Ok(())
    }
}

/// What authoring one update did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WebxdcAuthorOutcome {
    /// The update is stored locally and its body is ready for a friend packet.
    Authored { update: WebxdcUpdate, body: Vec<u8> },
    /// The instance is unknown to this device.
    UnknownInstance,
    /// The allocated sequence is already held with the same body.
    Duplicate,
    /// The allocated sequence is already held with another body.
    Conflict,
    /// The payload is not JSON text, so no update was authored.
    InvalidUpdate,
    /// HUNT-apps-2: the device is past its pace in this app
    /// ([`hub_core::webxdc_records::APP_UPDATE_PACE`]); nothing was stored or sent, and a write
    /// at `retry_at_ms` or later keeps it.
    TooFast { retry_at_ms: u64 },
    /// This device holds its whole share of the instance
    /// ([`WEBXDC_UPDATE_BYTES_PER_AUTHOR_DEVICE`]): nothing was stored or sent.
    Full,
}

/// What one admission did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WebxdcUpdateOutcome {
    /// The row was written; `serial` is its local arrival serial.
    Inserted { serial: u64 },
    /// This author sequence is already held with this exact body.
    Duplicate,
    /// This author sequence is already held with another body.
    Conflict,
    /// HUNT-apps-1/2: a friend's DM update past its author's pace
    /// ([`hub_core::webxdc_records::APP_UPDATE_PACE`]) on its signed time: judged the same way on
    /// every device, never sent by an honest author's host, dropped and counted.
    TooFast,
    /// The payload is not the JSON text the app update contract requires: the update is
    /// dropped and counted, so one bad row can never wedge the view.
    InvalidPayload,
    /// YI-2: the update falls past its author device's share of the instance
    /// ([`WEBXDC_UPDATE_BYTES_PER_AUTHOR_DEVICE`]): it is outside the longest prefix, in author
    /// sequence order, of that device's updates that fits the share. Other authors are judged
    /// on their own shares and still admitted. In sequence order nothing stored is deleted; a
    /// lower sequence that arrives late may push that same author device's highest rows out of
    /// the prefix, so every device keeps the same set. The refusal is counted and the host says
    /// so.
    Full,
    /// The instance is not here yet: the update waits for it in the bounded pending buffer.
    /// A full buffer refuses the update before its receipt ([`WebxdcStateError::WaitingFull`]),
    /// so its sender offers it again later.
    Pending,
    /// No instance of this account names that id.
    UnknownInstance,
    /// A friend's DM update written while this account blocked its author: never applied, not
    /// even after the unblock, but judged in its place so the author's later updates go on.
    WrittenWhileBlocked,
    /// YI-2 moderation: signed within the window of one of its author's purges in this instance
    /// ([`WebxdcStateRepository::follow_author_purges`]): refused, however often it is delivered again.
    Purged,
    /// The update names an older checkpoint of its author device than one this instance already
    /// holds ([`hub_core::webxdc::WEBXDC_UPDATE_EXT_CHECKPOINT`]): the newer checkpoint released
    /// it, as it released that device's earlier rows. Final, and not a refusal: every device
    /// keeps the same set.
    Released,
}

/// One update that reached this device before the DM that carries its instance. The key is
/// the verified author account, device and sequence; applying it assigns the local serial.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebxdcPendingUpdate {
    pub author_account: AccountId,
    pub author_device: DeviceId,
    pub author_serial: u64,
    pub payload: Vec<u8>,
    pub summary: String,
    pub seen: Vec<WebxdcSeen>,
    pub received_at_ms: u64,
    /// The packet's signed time, which the author's pace is judged on when the instance lands.
    pub signed_at_ms: u64,
    /// The checkpoint the update names, as signed (see [`WebxdcUpdate::checkpoint`]).
    pub checkpoint: u64,
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

pub(crate) fn instance_key(
    account: AccountId,
    instance: &WebxdcInstanceId,
) -> [u8; AccountId::BYTE_LEN + INSTANCE_ID_BYTES] {
    let mut key = [0_u8; AccountId::BYTE_LEN + INSTANCE_ID_BYTES];
    key[..AccountId::BYTE_LEN].copy_from_slice(account.as_bytes());
    key[AccountId::BYTE_LEN..].copy_from_slice(instance);
    key
}

fn message_key(
    account: AccountId,
    delivery: DeliveryId,
) -> [u8; AccountId::BYTE_LEN + DeliveryId::BYTE_LEN] {
    let mut key = [0_u8; AccountId::BYTE_LEN + DeliveryId::BYTE_LEN];
    key[..AccountId::BYTE_LEN].copy_from_slice(account.as_bytes());
    key[AccountId::BYTE_LEN..].copy_from_slice(delivery.as_bytes());
    key
}

fn update_prefix(account: AccountId, instance: &WebxdcInstanceId) -> Vec<u8> {
    instance_key(account, instance).to_vec()
}

pub(crate) fn update_key(account: AccountId, instance: &WebxdcInstanceId, serial: u64) -> Vec<u8> {
    let mut key = update_prefix(account, instance);
    key.extend_from_slice(&serial.to_be_bytes());
    key
}

/// "My Yapps": the activity index key, newest first: account || (u64::MAX - ms) || instance.
fn activity_key(account: AccountId, at_ms: u64, instance: &WebxdcInstanceId) -> Vec<u8> {
    let mut key = Vec::with_capacity(AccountId::BYTE_LEN + 8 + INSTANCE_ID_BYTES);
    key.extend_from_slice(account.as_bytes());
    key.extend_from_slice(&(u64::MAX - at_ms).to_be_bytes());
    key.extend_from_slice(instance);
    key
}

/// Moves `instance` to `at_ms` in the activity index, unless it already sits at or after it.
/// Called where an instance row is written and where an update is stored.
fn note_activity_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    instance: &WebxdcInstanceId,
    at_ms: u64,
) -> Result<(), WebxdcStateError> {
    let reverse_key = instance_key(account, instance);
    let mut reverse = write.open_table(schema::WEBXDC_ACTIVITY_AT)?;
    let mut index = write.open_table(schema::WEBXDC_ACTIVITY)?;
    let held = reverse
        .get(reverse_key.as_slice())?
        .map(|value| {
            value
                .value()
                .try_into()
                .map(u64::from_be_bytes)
                .map_err(|_| WebxdcStateError::Corrupt("activity row is invalid"))
        })
        .transpose()?;
    match held {
        Some(held) if held >= at_ms => return Ok(()),
        Some(held) => {
            index.remove(activity_key(account, held, instance).as_slice())?;
        }
        None => {}
    }
    index.insert(
        activity_key(account, at_ms, instance).as_slice(),
        [].as_slice(),
    )?;
    reverse.insert(reverse_key.as_slice(), at_ms.to_be_bytes().as_slice())?;
    Ok(())
}

/// Drops `instance` from the activity index (it was deleted or quarantined).
fn forget_activity_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    instance: &WebxdcInstanceId,
) -> Result<(), WebxdcStateError> {
    let reverse_key = instance_key(account, instance);
    let held = write
        .open_table(schema::WEBXDC_ACTIVITY_AT)?
        .remove(reverse_key.as_slice())?
        .and_then(|value| <[u8; 8]>::try_from(value.value()).ok())
        .map(u64::from_be_bytes);
    if let Some(held) = held {
        write
            .open_table(schema::WEBXDC_ACTIVITY)?
            .remove(activity_key(account, held, instance).as_slice())?;
    }
    Ok(())
}

/// YI-2: what one update counts against its author device's share. A logical size every
/// device computes the same from the signed body alone (payload, summary as signed, causal set
/// and a fixed overhead), never the locally sealed row, whose seal, local serial and arrival
/// time differ per device.
fn update_charge(payload: &[u8], summary: &str, seen: &[WebxdcSeen]) -> u64 {
    (payload.len() as u64)
        .saturating_add(summary.len() as u64)
        .saturating_add((seen.len() as u64).saturating_mul(SEEN_ENTRY_CHARGE))
        .saturating_add(UPDATE_BASE_CHARGE)
}

/// YI-2: one author device's share of one instance, the ledger row under its
/// [`cursor_key`] in `WEBXDC_UPDATE_USAGE`. `checkpoint` is the newest checkpoint any of its
/// delivered updates named: every held row names it, and rows naming an older one were
/// released. `charged` is the charge of its held rows (each one's charge is kept in its author
/// index entry), `highest` the highest author sequence held, and `edge`, when not 0, the lowest
/// author sequence naming `checkpoint` known to fall past the share: that one and every higher
/// one naming it stay out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct AuthorShare {
    charged: u64,
    highest: u64,
    edge: u64,
    checkpoint: u64,
}

impl AuthorShare {
    fn decode(bytes: &[u8]) -> Result<Self, WebxdcStateError> {
        let bytes: [u8; 32] = bytes
            .try_into()
            .map_err(|_| WebxdcStateError::Corrupt("author share row is invalid"))?;
        let word = |index: usize| {
            let mut value = [0_u8; 8];
            value.copy_from_slice(&bytes[index * 8..index * 8 + 8]);
            u64::from_be_bytes(value)
        };
        Ok(Self {
            charged: word(0),
            highest: word(1),
            edge: word(2),
            checkpoint: word(3),
        })
    }

    fn encode(self) -> [u8; 32] {
        let mut value = [0_u8; 32];
        value[..8].copy_from_slice(&self.charged.to_be_bytes());
        value[8..16].copy_from_slice(&self.highest.to_be_bytes());
        value[16..24].copy_from_slice(&self.edge.to_be_bytes());
        value[24..].copy_from_slice(&self.checkpoint.to_be_bytes());
        value
    }
}

/// What [`admit_to_share_in_write`] made of one update.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ShareVerdict {
    Admitted,
    /// Past its author device's share ([`WebxdcUpdateOutcome::Full`]).
    Full,
    /// It names an older checkpoint than the device's newest ([`WebxdcUpdateOutcome::Released`]).
    Released,
}

/// An author index entry: the row's local serial and its charge ([`update_charge`]).
fn encode_author_entry(local_serial: u64, charge: u64) -> [u8; 16] {
    let mut value = [0_u8; 16];
    value[..8].copy_from_slice(&local_serial.to_be_bytes());
    value[8..].copy_from_slice(&charge.to_be_bytes());
    value
}

fn decode_author_entry(bytes: &[u8]) -> Result<(u64, u64), WebxdcStateError> {
    let bytes: [u8; 16] = bytes
        .try_into()
        .map_err(|_| WebxdcStateError::Corrupt("update author index is invalid"))?;
    let mut local_serial = [0_u8; 8];
    let mut charge = [0_u8; 8];
    local_serial.copy_from_slice(&bytes[..8]);
    charge.copy_from_slice(&bytes[8..]);
    Ok((u64::from_be_bytes(local_serial), u64::from_be_bytes(charge)))
}

fn author_share_in_write(
    write: &redb::WriteTransaction,
    share_key: &[u8],
) -> Result<AuthorShare, WebxdcStateError> {
    write
        .open_table(schema::WEBXDC_UPDATE_USAGE)?
        .get(share_key)?
        .map_or(Ok(AuthorShare::default()), |value| {
            AuthorShare::decode(value.value())
        })
}

/// The checkpoint this account's device `author_device` names in its next update in
/// `instance`: `author_serial` when that update is a checkpoint, else its newest one held.
pub(crate) fn own_checkpoint_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    instance: &WebxdcInstanceId,
    author_device: DeviceId,
    author_serial: u64,
    checkpoint: bool,
) -> Result<u64, WebxdcStateError> {
    if checkpoint {
        return Ok(author_serial);
    }
    Ok(author_share_in_write(
        write,
        &cursor_key(account, instance, account, author_device),
    )?
    .checkpoint)
}

fn write_author_share_in_write(
    write: &redb::WriteTransaction,
    share_key: &[u8],
    share: AuthorShare,
) -> Result<(), WebxdcStateError> {
    write
        .open_table(schema::WEBXDC_UPDATE_USAGE)?
        .insert(share_key, share.encode().as_slice())?;
    Ok(())
}

/// The key of `author_account`'s purge markers in `instance`; one marker's key adds its purge.
fn author_purge_prefix(
    account: AccountId,
    instance: &WebxdcInstanceId,
    author_account: AccountId,
) -> Vec<u8> {
    let mut key = update_prefix(account, instance);
    key.extend_from_slice(author_account.as_bytes());
    key
}

fn author_purge_key(
    account: AccountId,
    instance: &WebxdcInstanceId,
    author_account: AccountId,
    purge: RoomOperationId,
) -> Vec<u8> {
    let mut key = author_purge_prefix(account, instance, author_account);
    key.extend_from_slice(purge.as_bytes());
    key
}

/// Whether an update `author_account` signed at `signed_at_ms` lies within the window of one
/// of its purge markers in `instance`: one range read over that author's markers.
fn author_purged_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    instance: &WebxdcInstanceId,
    author_account: AccountId,
    signed_at_ms: u64,
) -> Result<bool, WebxdcStateError> {
    let table = write.open_table(schema::WEBXDC_AUTHOR_PURGES)?;
    let prefix = author_purge_prefix(account, instance, author_account);
    for entry in table.range::<&[u8]>(prefix.as_slice()..)? {
        let (key, value) = entry?;
        if !key.value().starts_with(&prefix) {
            break;
        }
        let (since, cutoff) = decode_purge_window(value.value())?;
        if (since..=cutoff).contains(&signed_at_ms) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn decode_purge_window(value: &[u8]) -> Result<(u64, u64), WebxdcStateError> {
    let bytes: [u8; 16] = value
        .try_into()
        .map_err(|_| WebxdcStateError::Corrupt("author purge row is invalid"))?;
    Ok((
        u64::from_be_bytes(bytes[..8].try_into().unwrap()),
        u64::from_be_bytes(bytes[8..].try_into().unwrap()),
    ))
}

/// YI-2: judges one new update of `author_serial`, `charge` and `checkpoint` against its author
/// device's share ([`WEBXDC_UPDATE_BYTES_PER_AUTHOR_DEVICE`]) and returns what it made of it.
/// The caller has ruled out a duplicate or conflict through the author index.
///
/// The rule, the same on every device and for every author (this account's own devices too):
/// of one author device's delivered updates in one instance, only those naming the newest
/// checkpoint any of them names count ([`hub_core::webxdc::WEBXDC_UPDATE_EXT_CHECKPOINT`]); of
/// those, the kept set is the longest prefix in author sequence order whose cumulative charge
/// stays within the share. So the share is of live state: a checkpoint releases every row of
/// its device that names an older one.
///
/// - It names an older checkpoint than the ledger's: released, never stored.
/// - It names a newer one: every held row of the device is released (rows, author index
///   entries and DM history rows; each row once in its life), and the ledger starts again
///   from that checkpoint, with no edge: a row refused at an edge named the older checkpoint,
///   so it stays out under the newer one too. Then it is judged as below.
///
/// Among the rows naming the ledger's checkpoint, the prefix rule: a sequence
/// never delivered is no part of it (an honest device can lose a signed sequence and never
/// reissues it, so nothing waits for a gap). A refused row is not held, so the ledger keeps
/// its `edge`: the first sequence past the share, above which nothing is admitted.
///
/// - At or above the edge: refused (the prefix below it is unchanged and only grew).
/// - Held rows plus this one fit the share: admitted wherever it falls, since every prefix of
///   a set within the share is within it too, and the edge row still does not fit.
/// - It does not fit and lies above every held row: refused, and it becomes the edge.
/// - It does not fit and lies below a held row (out of order at the share's edge): held rows
///   are evicted from the top (their rows, author index entries and DM history rows, counted
///   in `dropped_updates`) until it fits, and the lowest evicted one becomes the edge; when it
///   does not fit with no held row above it left, it is refused and becomes the edge.
///
/// Determinism: by induction over arrivals, the held set is always the longest fitting
/// prefix of the delivered set and the edge its first row past the share, whatever the order
/// the updates arrived in and whatever other authors wrote. Cost: one ledger read in order;
/// only the last case reads that one author device's index entries (never its rows), from
/// the top down, and every entry it reads but one is evicted, so a row is read there at most
/// once in its life plus once per arrival: linear in the author's updates whatever their
/// order (a hostile author delivering its sequences in descending order included).
fn admit_to_share_in_write(
    write: &redb::WriteTransaction,
    record: &mut WebxdcInstance,
    author_account: AccountId,
    author_device: DeviceId,
    author_serial: u64,
    charge: u64,
    checkpoint: u64,
) -> Result<ShareVerdict, WebxdcStateError> {
    let (account, instance) = (record.account, record.instance);
    let share_key = cursor_key(account, &instance, author_account, author_device);
    let mut share = author_share_in_write(write, &share_key)?;
    if checkpoint < share.checkpoint {
        return Ok(ShareVerdict::Released);
    }
    if checkpoint > share.checkpoint {
        release_author_rows_in_write(write, record, author_account, author_device)?;
        share = AuthorShare {
            checkpoint,
            ..AuthorShare::default()
        };
    }
    if share.edge != 0 && author_serial >= share.edge {
        return Ok(ShareVerdict::Full);
    }
    if let Some(charged) = share
        .charged
        .checked_add(charge)
        .filter(|charged| *charged <= WEBXDC_UPDATE_BYTES_PER_AUTHOR_DEVICE)
    {
        share.charged = charged;
        share.highest = share.highest.max(author_serial);
        write_author_share_in_write(write, &share_key, share)?;
        return Ok(ShareVerdict::Admitted);
    }
    if author_serial > share.highest {
        share.edge = author_serial;
        write_author_share_in_write(write, &share_key, share)?;
        return Ok(ShareVerdict::Full);
    }
    // Out of order at the share's edge. The held rows are a fitting prefix, so the kept set is
    // that prefix cut from its top until this row fits, or, when it does not fit even after
    // every held row above it went, the rows below it. Each row read past the first leaves.
    let mut charged = share.charged;
    let mut edge = share.edge;
    let mut evicted = Vec::new();
    let mut kept_above = None;
    {
        let authors = write.open_table(schema::WEBXDC_UPDATE_AUTHORS)?;
        let above = author_key(
            account,
            &instance,
            author_account,
            author_device,
            author_serial.saturating_add(1),
        );
        let top = author_key(account, &instance, author_account, author_device, u64::MAX);
        for entry in authors
            .range::<&[u8]>(above.as_slice()..=top.as_slice())?
            .rev()
        {
            let (row_key, value) = entry?;
            note_share_index_read();
            let sequence = <[u8; 8]>::try_from(&row_key.value()[share_key.len()..])
                .map(u64::from_be_bytes)
                .map_err(|_| WebxdcStateError::Corrupt("update author index key is invalid"))?;
            if fits_share(charged, charge) {
                kept_above = Some(sequence);
                break;
            }
            let (local_serial, row_charge) = decode_author_entry(value.value())?;
            charged = charged.saturating_sub(row_charge);
            edge = sequence;
            evicted.push((sequence, local_serial));
        }
    }
    let admitted = fits_share(charged, charge);
    let highest = match kept_above {
        Some(sequence) => sequence,
        None if admitted => author_serial,
        None => {
            edge = author_serial;
            let authors = write.open_table(schema::WEBXDC_UPDATE_AUTHORS)?;
            let below = author_key(account, &instance, author_account, author_device, 0);
            let at = author_key(
                account,
                &instance,
                author_account,
                author_device,
                author_serial,
            );
            let last = authors
                .range::<&[u8]>(below.as_slice()..at.as_slice())?
                .next_back()
                .transpose()?;
            note_share_index_read();
            match last {
                Some((row_key, _)) => <[u8; 8]>::try_from(&row_key.value()[share_key.len()..])
                    .map(u64::from_be_bytes)
                    .map_err(|_| WebxdcStateError::Corrupt("update author index key is invalid"))?,
                None => 0,
            }
        }
    };
    for (sequence, local_serial) in &evicted {
        let index_key = author_key(account, &instance, author_account, author_device, *sequence);
        write
            .open_table(schema::WEBXDC_UPDATE_AUTHORS)?
            .remove(index_key.as_slice())?;
        write
            .open_table(schema::WEBXDC_UPDATES)?
            .remove(update_key(account, &instance, *local_serial).as_slice())?;
        if let Some(peer) = record.dm_peer() {
            crate::message_archive::remove_app_update_in_write(
                write,
                account,
                peer,
                instance,
                *local_serial,
            )
            .map_err(|_| {
                WebxdcStateError::Corrupt("mini app update history row could not be removed")
            })?;
        }
    }
    let evicted = u32::try_from(evicted.len()).unwrap_or(u32::MAX);
    record.dropped_updates = record.dropped_updates.saturating_add(evicted);
    write_author_share_in_write(
        write,
        &share_key,
        AuthorShare {
            charged: if admitted {
                charged.saturating_add(charge)
            } else {
                charged
            },
            highest,
            edge,
            checkpoint: share.checkpoint,
        },
    )?;
    Ok(if admitted {
        ShareVerdict::Admitted
    } else {
        ShareVerdict::Full
    })
}

/// A newer checkpoint of `author_device` arrived: every row of that device held in the instance
/// names an older one, so each goes with its author index entry and, in a DM, its history row.
/// Linear in the rows released, each of which is released once in its life. The carried state
/// row has no author index entry and stays.
fn release_author_rows_in_write(
    write: &redb::WriteTransaction,
    record: &WebxdcInstance,
    author_account: AccountId,
    author_device: DeviceId,
) -> Result<(), WebxdcStateError> {
    let (account, instance) = (record.account, record.instance);
    let start = author_key(account, &instance, author_account, author_device, 0);
    let end = author_key(account, &instance, author_account, author_device, u64::MAX);
    let mut released = Vec::new();
    {
        let mut authors = write.open_table(schema::WEBXDC_UPDATE_AUTHORS)?;
        for entry in authors.range::<&[u8]>(start.as_slice()..=end.as_slice())? {
            let (row_key, value) = entry?;
            let (local_serial, _) = decode_author_entry(value.value())?;
            released.push((row_key.value().to_vec(), local_serial));
        }
        for (row_key, _) in &released {
            authors.remove(row_key.as_slice())?;
        }
    }
    {
        let mut updates = write.open_table(schema::WEBXDC_UPDATES)?;
        for (_, local_serial) in &released {
            updates.remove(update_key(account, &instance, *local_serial).as_slice())?;
        }
    }
    if let Some(peer) = record.dm_peer() {
        for (_, local_serial) in &released {
            crate::message_archive::remove_app_update_in_write(
                write,
                account,
                peer,
                instance,
                *local_serial,
            )
            .map_err(|_| {
                WebxdcStateError::Corrupt("mini app update history row could not be removed")
            })?;
        }
    }
    Ok(())
}

/// Whether a row of `charge` fits beside `charged` in one author device's share.
fn fits_share(charged: u64, charge: u64) -> bool {
    charged
        .checked_add(charge)
        .is_some_and(|total| total <= WEBXDC_UPDATE_BYTES_PER_AUTHOR_DEVICE)
}

#[cfg(test)]
thread_local! {
    /// Test-only: the author index entries this thread's out-of-order admissions read.
    static SHARE_INDEX_READS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn note_share_index_read() {
    SHARE_INDEX_READS.with(|reads| reads.set(reads.get() + 1));
}

#[cfg(not(test))]
fn note_share_index_read() {}

fn author_key(
    account: AccountId,
    instance: &WebxdcInstanceId,
    author_account: AccountId,
    author_device: DeviceId,
    author_serial: u64,
) -> Vec<u8> {
    let mut key = update_prefix(account, instance);
    key.extend_from_slice(author_account.as_bytes());
    key.extend_from_slice(author_device.as_bytes());
    key.extend_from_slice(&author_serial.to_be_bytes());
    key
}

fn cursor_key(
    account: AccountId,
    instance: &WebxdcInstanceId,
    author_account: AccountId,
    author_device: DeviceId,
) -> Vec<u8> {
    let mut key = update_prefix(account, instance);
    key.extend_from_slice(author_account.as_bytes());
    key.extend_from_slice(author_device.as_bytes());
    key
}

/// The most updates one instance may hold from this account's own devices before its DM
/// arrives.
pub const WEBXDC_PENDING_UPDATES_PER_INSTANCE: usize = 60;

/// The most updates one friend may have waiting, across every instance id it names: the
/// instance id is the sender's choice, so the bound is the sender's, not the instance's.
pub const WEBXDC_PENDING_UPDATES_PER_AUTHOR: usize = 60;

/// The most bytes of sealed rows one friend may have waiting, across every instance id.
pub const WEBXDC_PENDING_BYTES_PER_AUTHOR: usize = 512 * 1024;

/// A waiting update older than this is deleted instead of applied.
pub const WEBXDC_PENDING_UPDATE_TTL_MS: u64 = 24 * 60 * 60 * 1000;

/// A waiting row's key leads with the author, so one prefix scan bounds a sender across every
/// instance id it names: account, author account, instance, author device, author serial.
fn pending_author_prefix(account: AccountId, author_account: AccountId) -> Vec<u8> {
    let mut key = Vec::with_capacity(AccountId::BYTE_LEN * 2);
    key.extend_from_slice(account.as_bytes());
    key.extend_from_slice(author_account.as_bytes());
    key
}

fn pending_instance_prefix(
    account: AccountId,
    author_account: AccountId,
    instance: &WebxdcInstanceId,
) -> Vec<u8> {
    let mut key = pending_author_prefix(account, author_account);
    key.extend_from_slice(instance);
    key
}

fn pending_key(
    account: AccountId,
    instance: &WebxdcInstanceId,
    update: &WebxdcPendingUpdate,
) -> Vec<u8> {
    let mut key = pending_instance_prefix(account, update.author_account, instance);
    key.extend_from_slice(update.author_device.as_bytes());
    key.extend_from_slice(&update.author_serial.to_be_bytes());
    key
}

/// The instance a waiting row's key names.
fn pending_key_instance(key: &[u8]) -> Option<WebxdcInstanceId> {
    key.get(AccountId::BYTE_LEN * 2..AccountId::BYTE_LEN * 2 + INSTANCE_ID_BYTES)?
        .try_into()
        .ok()
}

/// The author account a waiting row's key names.
fn pending_key_author(key: &[u8]) -> Option<AccountId> {
    let bytes: [u8; 32] = key
        .get(AccountId::BYTE_LEN..AccountId::BYTE_LEN * 2)?
        .try_into()
        .ok()?;
    Some(AccountId::from_bytes(bytes))
}

#[derive(Serialize, Deserialize)]
struct SealedPendingRow {
    author_account: AccountId,
    author_device: DeviceId,
    author_serial: u64,
    received_at_ms: u64,
    signed_at_ms: u64,
    checkpoint: u64,
    sealed: Vec<u8>,
}

fn encode_pending(
    update: &WebxdcPendingUpdate,
    key: &hub_crypto::WebxdcStorageKey,
    account: AccountId,
    instance: &WebxdcInstanceId,
) -> Result<Vec<u8>, WebxdcStateError> {
    let plaintext = postcard::to_allocvec(&SealedUpdateContent {
        payload: update.payload.clone(),
        summary: update.summary.clone(),
        seen: update.seen.clone(),
    })
    .map_err(|_| WebxdcStateError::Corrupt("pending update row could not be encoded"))?;
    let instance_hex = data_encoding::HEXLOWER.encode(instance);
    let sealed = key
        .seal(
            account,
            &instance_hex,
            &plaintext,
            &mut hub_crypto::OsEntropy,
        )
        .map_err(|_| WebxdcStateError::Corrupt("pending update row could not be sealed"))?;
    let row = postcard::to_allocvec(&SealedPendingRow {
        author_account: update.author_account,
        author_device: update.author_device,
        author_serial: update.author_serial,
        received_at_ms: update.received_at_ms,
        signed_at_ms: update.signed_at_ms,
        checkpoint: update.checkpoint,
        sealed,
    })
    .map_err(|_| WebxdcStateError::Corrupt("pending update row could not be encoded"))?;
    let mut encoded = Vec::with_capacity(1 + row.len());
    encoded.push(ROW_VERSION);
    encoded.extend_from_slice(&row);
    Ok(encoded)
}

/// A waiting row's clear part: its author, sequence and arrival time, read without the key.
fn decode_pending_outer(row: &[u8]) -> Result<SealedPendingRow, WebxdcStateError> {
    let (version, encoded) = row
        .split_first()
        .ok_or(WebxdcStateError::Corrupt("pending update row is empty"))?;
    if *version != ROW_VERSION {
        return Err(WebxdcStateError::Corrupt(
            "pending update row version is unsupported",
        ));
    }
    postcard::from_bytes(encoded)
        .map_err(|_| WebxdcStateError::Corrupt("pending update row does not decode"))
}

fn decode_pending(
    row: &[u8],
    key: &hub_crypto::WebxdcStorageKey,
    account: AccountId,
    instance: &WebxdcInstanceId,
) -> Result<WebxdcPendingUpdate, WebxdcStateError> {
    let stored = decode_pending_outer(row)?;
    let instance_hex = data_encoding::HEXLOWER.encode(instance);
    let plaintext = key
        .open(account, &instance_hex, &stored.sealed)
        .map_err(|_| WebxdcStateError::Corrupt("pending update row could not be opened"))?;
    let content: SealedUpdateContent = postcard::from_bytes(&plaintext)
        .map_err(|_| WebxdcStateError::Corrupt("pending update row content does not decode"))?;
    let update = WebxdcPendingUpdate {
        author_account: stored.author_account,
        author_device: stored.author_device,
        author_serial: stored.author_serial,
        payload: content.payload,
        summary: content.summary,
        seen: content.seen,
        received_at_ms: stored.received_at_ms,
        signed_at_ms: stored.signed_at_ms,
        checkpoint: stored.checkpoint,
    };
    if update.author_serial == 0
        || update.checkpoint > update.author_serial
        || all_zero(update.author_account.as_bytes())
        || all_zero(update.author_device.as_bytes())
        || update.payload.len() > WEBXDC_MAX_UPDATE_BYTES
        || update.summary.len() > WEBXDC_MAX_SUMMARY_BYTES
        || update.seen.len() > WEBXDC_MAX_SEEN
    {
        return Err(WebxdcStateError::Corrupt(
            "pending update row is out of bounds",
        ));
    }
    Ok(update)
}

/// Keep an update whose instance is not here yet. A friend's waiting rows are bounded in count
/// and bytes across every instance id it names (the id is its choice); this account's own
/// devices are bounded per instance. Rows past their TTL go on every buffer and every sweep
/// ([`sweep_pending_in_write`]), so a sender that never sends the instance cannot grow the store.
fn buffer_pending_update(
    write: &redb::WriteTransaction,
    key_for_row: &hub_crypto::WebxdcStorageKey,
    account: AccountId,
    instance: &WebxdcInstanceId,
    update: WebxdcPendingUpdate,
) -> Result<WebxdcUpdateOutcome, WebxdcStateError> {
    let own = update.author_account == account;
    let prefix = if own {
        pending_instance_prefix(account, account, instance)
    } else {
        pending_author_prefix(account, update.author_account)
    };
    let row_key = pending_key(account, instance, &update);
    let mut live = 0_usize;
    let mut live_bytes = 0_usize;
    let mut expired = Vec::new();
    let mut existing = None;
    {
        let table = write.open_table(schema::WEBXDC_PENDING_UPDATES)?;
        for entry in table.range::<&[u8]>(prefix.as_slice()..)? {
            let (key, value) = entry?;
            if !key.value().starts_with(&prefix) {
                break;
            }
            let stored = decode_pending_outer(value.value())?;
            if update.received_at_ms.saturating_sub(stored.received_at_ms)
                > WEBXDC_PENDING_UPDATE_TTL_MS
            {
                expired.push(key.value().to_vec());
                continue;
            }
            live += 1;
            live_bytes = live_bytes.saturating_add(value.value().len());
            // HUNT-apps-5: a held row that no longer opens is replaced by this delivery.
            if key.value() == row_key.as_slice() {
                existing = decode_pending(value.value(), key_for_row, account, instance).ok();
            }
        }
    }
    {
        let mut table = write.open_table(schema::WEBXDC_PENDING_UPDATES)?;
        for key in expired {
            table.remove(key.as_slice())?;
        }
    }
    if let Some(stored) = existing {
        return Ok(
            if stored.payload == update.payload
                && stored.summary == update.summary
                && stored.seen == update.seen
            {
                WebxdcUpdateOutcome::Duplicate
            } else {
                WebxdcUpdateOutcome::Conflict
            },
        );
    }
    let encoded = encode_pending(&update, key_for_row, account, instance)?;
    let full = if own {
        live >= WEBXDC_PENDING_UPDATES_PER_INSTANCE
    } else {
        live >= WEBXDC_PENDING_UPDATES_PER_AUTHOR
            || live_bytes.saturating_add(encoded.len()) > WEBXDC_PENDING_BYTES_PER_AUTHOR
    };
    // HUNT-apps-1: never receipted and then dropped: the receipt fails, and the sender offers
    // the update again once the instance (or room in the buffer) is here.
    if full {
        return Err(WebxdcStateError::WaitingFull);
    }
    write
        .open_table(schema::WEBXDC_PENDING_UPDATES)?
        .insert(row_key.as_slice(), encoded.as_slice())?;
    Ok(WebxdcUpdateOutcome::Pending)
}

/// One waiting row as stored: its key and its sealed value.
type PendingRow = (Vec<u8>, Vec<u8>);

/// The waiting rows of `instance` from the only two authors that can ever apply to it: the
/// instance's peer and this account's own devices. Another author's rows for the id are left
/// to the sweep; they would be refused anyway.
fn pending_rows_of_instance(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    instance: &WebxdcInstanceId,
) -> Result<Vec<PendingRow>, WebxdcStateError> {
    let table = write.open_table(schema::WEBXDC_PENDING_UPDATES)?;
    let mut rows = Vec::new();
    let mut authors = vec![peer];
    if peer != account {
        authors.push(account);
    }
    for author in authors {
        let prefix = pending_instance_prefix(account, author, instance);
        for entry in table.range::<&[u8]>(prefix.as_slice()..)? {
            let (key, value) = entry?;
            if !key.value().starts_with(&prefix) {
                break;
            }
            rows.push((key.value().to_vec(), value.value().to_vec()));
        }
    }
    Ok(rows)
}

/// Whether a waiting row is past its TTL at `now_ms`; a row that does not decode is too.
fn pending_expired(row: &[u8], now_ms: u64) -> bool {
    decode_pending_outer(row).map_or(true, |row| {
        now_ms.saturating_sub(row.received_at_ms) > WEBXDC_PENDING_UPDATE_TTL_MS
    })
}

/// The account view's write drops the waiting rows of every friend no longer `accepted`
/// (blocked or removed), with the expired ones, as the profile cache is reclaimed there.
pub(crate) fn reclaim_pending_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    accepted: &std::collections::BTreeSet<AccountId>,
    now_ms: u64,
) -> Result<(), StoreError> {
    sweep_pending_in_write(write, account, now_ms, |author| accepted.contains(&author))
        .map(|_| ())
        .map_err(|error| match error {
            WebxdcStateError::Store(error) => error,
            _ => StoreError::Corrupt("mini app waiting updates could not be reclaimed"),
        })
}

/// The account view's per-peer write drops every waiting row of `author` once it is no longer
/// `accepted` (blocked or removed); one prefix range, so the cost is that author's rows only.
pub(crate) fn reclaim_pending_of_author_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    author: AccountId,
) -> Result<(), StoreError> {
    if author == account {
        return Ok(());
    }
    let mut prefix = account.as_bytes().to_vec();
    prefix.extend_from_slice(author.as_bytes());
    let mut table = write.open_table(schema::WEBXDC_PENDING_UPDATES)?;
    let keys = table
        .range::<&[u8]>(prefix.as_slice()..)?
        .map(|entry| entry.map(|(key, _)| key.value().to_vec()))
        .take_while(|key| key.as_ref().map_or(true, |key| key.starts_with(&prefix)))
        .collect::<Result<Vec<_>, _>>()?;
    for key in keys {
        table.remove(key.as_slice())?;
    }
    Ok(())
}

/// Delete `account`'s waiting rows past their TTL at `now_ms`, and every row of a friend
/// `keep` refuses (one blocked or removed since); this account's own rows only expire. The
/// clear part of a row is enough, so no key is needed. Returns how many rows went.
pub(crate) fn sweep_pending_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    now_ms: u64,
    keep: impl Fn(AccountId) -> bool,
) -> Result<usize, WebxdcStateError> {
    let mut gone = Vec::new();
    {
        let table = write.open_table(schema::WEBXDC_PENDING_UPDATES)?;
        for entry in table.range::<&[u8]>(account.as_bytes().as_slice()..)? {
            let (key, value) = entry?;
            if !key.value().starts_with(account.as_bytes()) {
                break;
            }
            let expired = pending_expired(value.value(), now_ms);
            let kept = pending_key_author(key.value())
                .is_some_and(|author| author == account || keep(author));
            if expired || !kept {
                gone.push(key.value().to_vec());
            }
        }
    }
    let mut table = write.open_table(schema::WEBXDC_PENDING_UPDATES)?;
    for key in &gone {
        table.remove(key.as_slice())?;
    }
    Ok(gone.len())
}

/// Apply every waiting update of a new instance, oldest arrival first, and delete the rows.
/// A row past its TTL is deleted without applying.
fn replay_pending_updates(
    write: &redb::WriteTransaction,
    seal_key: &hub_crypto::WebxdcStorageKey,
    record: &WebxdcInstance,
    now_ms: u64,
) -> Result<(), WebxdcStateError> {
    // Only a DM instance has waiting rows: a channel's updates wait in the channel itself.
    let Some(peer) = record.dm_peer() else {
        return Ok(());
    };
    let mut pending = Vec::new();
    let mut unreadable = Vec::new();
    for (key, value) in pending_rows_of_instance(write, record.account, peer, &record.instance)? {
        // HUNT-apps-5: a waiting row that no longer opens is dropped on its own; it never
        // blocks the DM that carries the instance.
        match decode_pending(&value, seal_key, record.account, &record.instance) {
            Ok(update) => pending.push((key, update)),
            Err(_) => unreadable.push(key),
        }
    }
    // Each author device in sequence order: a friend's update is judged only after its
    // predecessor (review 5.2).
    pending.sort_by_key(|(_, update)| {
        (
            update.author_account,
            update.author_device,
            update.author_serial,
        )
    });
    {
        let mut table = write.open_table(schema::WEBXDC_PENDING_UPDATES)?;
        for key in pending.iter().map(|(key, _)| key).chain(&unreadable) {
            table.remove(key.as_slice())?;
        }
    }
    for (_, update) in pending {
        if now_ms.saturating_sub(update.received_at_ms) > WEBXDC_PENDING_UPDATE_TTL_MS {
            continue;
        }
        match append_pending_in_write(write, seal_key, record.account, &record.instance, update) {
            Ok(_) => {}
            // The waiting author is not in this instance's conversation after all:
            // the instance still lands and the stranger's row is gone.
            Err(WebxdcStateError::AuthorNotInConversation) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// `room(32) || channel(32)`: one opened app room's key.
fn app_room_key(room_id: RoomId, channel_id: RoomChannelId) -> [u8; 64] {
    let mut key = [0_u8; 64];
    key[..32].copy_from_slice(room_id.as_bytes());
    key[32..].copy_from_slice(channel_id.as_bytes());
    key
}

pub(crate) fn encode_instance(record: &WebxdcInstance) -> Result<Vec<u8>, WebxdcStateError> {
    let encoded = postcard::to_allocvec(record)
        .map_err(|_| WebxdcStateError::Corrupt("instance row could not be encoded"))?;
    let mut row = Vec::with_capacity(1 + encoded.len());
    row.push(INSTANCE_ROW_VERSION);
    row.extend_from_slice(&encoded);
    Ok(row)
}

pub(crate) fn decode_instance(row: &[u8]) -> Result<WebxdcInstance, WebxdcStateError> {
    let (version, encoded) = row
        .split_first()
        .ok_or(WebxdcStateError::Corrupt("instance row is empty"))?;
    if *version != INSTANCE_ROW_VERSION {
        return Err(WebxdcStateError::Corrupt(
            "instance row version is unsupported",
        ));
    }
    let record: WebxdcInstance = postcard::from_bytes(encoded)
        .map_err(|_| WebxdcStateError::Corrupt("instance row does not decode"))?;
    let place_named = match record.place {
        WebxdcPlace::Dm { peer, .. } => !all_zero(peer.as_bytes()),
        WebxdcPlace::Channel {
            room_id,
            channel_id,
            create_operation_id,
            bundle_origin,
        } => {
            !all_zero(room_id.as_bytes())
                && !all_zero(channel_id.as_bytes())
                && !all_zero(create_operation_id.as_bytes())
                && !all_zero(bundle_origin.as_bytes())
        }
        WebxdcPlace::AppRoom {
            room_id,
            channel_id,
            lane_id,
            pin_operation_id,
            bundle_hash,
            bundle_create,
            bundle_origin,
            ..
        } => {
            !all_zero(room_id.as_bytes())
                && !all_zero(channel_id.as_bytes())
                && !all_zero(lane_id.as_bytes())
                && !all_zero(pin_operation_id.as_bytes())
                && !all_zero(&bundle_hash)
                && !all_zero(bundle_create.as_bytes())
                && !all_zero(bundle_origin.as_bytes())
        }
    };
    if all_zero(&record.instance)
        || all_zero(&record.salt)
        || all_zero(&record.bundle_hash)
        || !place_named
    {
        return Err(WebxdcStateError::Corrupt(
            "instance row names no instance or peer",
        ));
    }
    Ok(record)
}

/// The app content of one update row, sealed with the device key. Only the indexing
/// metadata (serial, author, time) stays clear.
#[derive(Serialize, Deserialize)]
struct SealedUpdateContent {
    payload: Vec<u8>,
    summary: String,
    seen: Vec<WebxdcSeen>,
}

#[derive(Serialize, Deserialize)]
struct SealedUpdateRow {
    local_serial: u64,
    author_account: AccountId,
    author_device: DeviceId,
    author_serial: u64,
    received_at_ms: u64,
    carry: bool,
    signed_at_ms: u64,
    checkpoint: u64,
    sealed: Vec<u8>,
}

fn encode_update(
    update: &WebxdcUpdate,
    key: &hub_crypto::WebxdcStorageKey,
    account: AccountId,
    instance: &WebxdcInstanceId,
) -> Result<Vec<u8>, WebxdcStateError> {
    update.validate()?;
    let plaintext = postcard::to_allocvec(&SealedUpdateContent {
        payload: update.payload.clone(),
        summary: update.summary.clone(),
        seen: update.seen.clone(),
    })
    .map_err(|_| WebxdcStateError::Corrupt("update row could not be encoded"))?;
    let instance_hex = data_encoding::HEXLOWER.encode(instance);
    let sealed = key
        .seal(
            account,
            &instance_hex,
            &plaintext,
            &mut hub_crypto::OsEntropy,
        )
        .map_err(|_| WebxdcStateError::Corrupt("update row could not be sealed"))?;
    let row = postcard::to_allocvec(&SealedUpdateRow {
        local_serial: update.local_serial,
        author_account: update.author_account,
        author_device: update.author_device,
        author_serial: update.author_serial,
        received_at_ms: update.received_at_ms,
        carry: update.carry,
        signed_at_ms: update.signed_at_ms,
        checkpoint: update.checkpoint,
        sealed,
    })
    .map_err(|_| WebxdcStateError::Corrupt("update row could not be encoded"))?;
    let mut encoded = Vec::with_capacity(1 + row.len());
    encoded.push(ROW_VERSION);
    encoded.extend_from_slice(&row);
    Ok(encoded)
}

pub(crate) fn decode_update(
    row: &[u8],
    key: &hub_crypto::WebxdcStorageKey,
    account: AccountId,
    instance: &WebxdcInstanceId,
) -> Result<WebxdcUpdate, WebxdcStateError> {
    let (version, encoded) = row
        .split_first()
        .ok_or(WebxdcStateError::Corrupt("update row is empty"))?;
    if *version != ROW_VERSION {
        return Err(WebxdcStateError::Corrupt(
            "update row version is unsupported",
        ));
    }
    let stored: SealedUpdateRow = postcard::from_bytes(encoded)
        .map_err(|_| WebxdcStateError::Corrupt("update row does not decode"))?;
    let instance_hex = data_encoding::HEXLOWER.encode(instance);
    let plaintext = key
        .open(account, &instance_hex, &stored.sealed)
        .map_err(|_| WebxdcStateError::Corrupt("update row could not be opened"))?;
    let content: SealedUpdateContent = postcard::from_bytes(&plaintext)
        .map_err(|_| WebxdcStateError::Corrupt("update row content does not decode"))?;
    let update = WebxdcUpdate {
        local_serial: stored.local_serial,
        author_account: stored.author_account,
        author_device: stored.author_device,
        author_serial: stored.author_serial,
        payload: content.payload,
        summary: content.summary,
        seen: content.seen,
        received_at_ms: stored.received_at_ms,
        carry: stored.carry,
        signed_at_ms: stored.signed_at_ms,
        checkpoint: stored.checkpoint,
    };
    update.validate()?;
    Ok(update)
}

/// The mini app instances and updates one account holds.
pub struct WebxdcStateRepository<'store> {
    store: &'store Store,
}

impl<'store> WebxdcStateRepository<'store> {
    pub(crate) const fn new(store: &'store Store) -> Self {
        Self { store }
    }

    /// One instance of `account`, if this device holds it. A row that no longer decodes is
    /// quarantined with everything it owns (HUNT-apps-4: the app starts fresh, its place
    /// builds it again) and reads as absent.
    pub fn instance(
        &self,
        account: AccountId,
        instance: &WebxdcInstanceId,
    ) -> Result<Option<WebxdcInstance>, WebxdcStateError> {
        {
            let read = self.store.database().begin_read()?;
            let table = read.open_table(schema::WEBXDC_INSTANCES)?;
            let Some(value) = table.get(instance_key(account, instance).as_slice())? else {
                return Ok(None);
            };
            if let Ok(record) = decode_instance(value.value()) {
                return Ok(Some(record));
            }
        }
        let write = crate::durable_write(&self.store.database())?;
        let record = instance_in_write(&write, account, instance)?;
        write.commit()?;
        Ok(record)
    }

    /// The instance named by the DM `delivery`, if any.
    pub fn instance_for_message(
        &self,
        account: AccountId,
        delivery: DeliveryId,
    ) -> Result<Option<WebxdcInstanceId>, WebxdcStateError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::WEBXDC_INSTANCE_MESSAGES)?;
        let Some(value) = table.get(message_key(account, delivery).as_slice())? else {
            return Ok(None);
        };
        let instance: WebxdcInstanceId = value
            .value()
            .try_into()
            .map_err(|_| WebxdcStateError::Corrupt("instance message index is invalid"))?;
        Ok(Some(instance))
    }

    /// A number that changes whenever one of `account`'s instances is added or deleted, in that
    /// write: one point read. It is meant for a map built in this process; an earlier version
    /// does not keep it.
    pub fn instances_revision(&self, account: AccountId) -> Result<u64, WebxdcStateError> {
        let read = self.store.database().begin_read()?;
        Ok(read
            .open_table(schema::WEBXDC_INSTANCES_REVISION)?
            .get(account.as_bytes().as_slice())?
            .and_then(|value| <[u8; 8]>::try_from(value.value()).ok())
            .map_or(0, u64::from_be_bytes))
    }

    /// Every instance of `account`, by instance id: one range over the account's own rows. A
    /// row that no longer decodes is left out (HUNT-apps-4); reading it alone quarantines it
    /// ([`Self::instance`]).
    pub fn instances(&self, account: AccountId) -> Result<Vec<WebxdcInstance>, WebxdcStateError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::WEBXDC_INSTANCES)?;
        let mut instances = Vec::new();
        for entry in table.range::<&[u8]>(account.as_bytes().as_slice()..)? {
            let (key, value) = entry?;
            if !key.value().starts_with(account.as_bytes()) {
                break;
            }
            match decode_instance(value.value()) {
                Ok(record) => instances.push(record),
                Err(error) => tracing::warn!(?error, "an unreadable mini app row is skipped"),
            }
        }
        Ok(instances)
    }

    /// "My Yapps": a page of `account`'s instances, the most recently active first, after
    /// `after`. The activity index is ordered, so a call reads index rows from `after` on and one
    /// instance row per index row, never the account's whole set: it stops when `limit` rows were
    /// kept, or after `scan_budget` index rows (rows `keep` refused count, so a chat that was left
    /// cannot make one call read the whole account). `next` continues from the last row read.
    pub fn recent_instances(
        &self,
        account: AccountId,
        after: Option<&WebxdcActivityCursor>,
        limit: usize,
        scan_budget: usize,
        keep: &mut dyn FnMut(&WebxdcInstance) -> bool,
    ) -> Result<WebxdcRecentPage, WebxdcStateError> {
        let read = self.store.database().begin_read()?;
        let index = read.open_table(schema::WEBXDC_ACTIVITY)?;
        let instances = read.open_table(schema::WEBXDC_INSTANCES)?;
        let prefix = account.as_bytes().as_slice();
        let start = after.map_or_else(
            || prefix.to_vec(),
            |cursor| activity_key(account, cursor.at_ms, &cursor.instance),
        );
        let bound = if after.is_some() {
            std::ops::Bound::Excluded(start.as_slice())
        } else {
            std::ops::Bound::Included(start.as_slice())
        };
        let mut entries = index.range::<&[u8]>((bound, std::ops::Bound::Unbounded))?;
        let mut page = WebxdcRecentPage {
            rows: Vec::new(),
            next: None,
            scanned: 0,
        };
        let mut last = None;
        while page.rows.len() < limit && page.scanned < scan_budget {
            let Some(entry) = entries.next() else {
                return Ok(page);
            };
            let (key, _) = entry?;
            let key = key.value();
            if !key.starts_with(prefix) || key.len() != AccountId::BYTE_LEN + 8 + INSTANCE_ID_BYTES
            {
                return Ok(page);
            }
            page.scanned += 1;
            let mut inverted = [0_u8; 8];
            inverted.copy_from_slice(&key[AccountId::BYTE_LEN..AccountId::BYTE_LEN + 8]);
            let at_ms = u64::MAX - u64::from_be_bytes(inverted);
            let mut instance = [0_u8; INSTANCE_ID_BYTES];
            instance.copy_from_slice(&key[AccountId::BYTE_LEN + 8..]);
            last = Some(WebxdcActivityCursor { at_ms, instance });
            let Some(value) = instances.get(instance_key(account, &instance).as_slice())? else {
                continue;
            };
            match decode_instance(value.value()) {
                Ok(record) => {
                    if keep(&record) {
                        page.rows.push(WebxdcRecentInstance {
                            record,
                            last_activity_ms: at_ms,
                        });
                    }
                }
                Err(error) => tracing::warn!(?error, "an unreadable mini app row is skipped"),
            }
        }
        // Stopped by the limit or the budget: there is a next page when another row follows.
        if entries
            .next()
            .transpose()?
            .is_some_and(|(key, _)| key.value().starts_with(prefix))
        {
            page.next = last;
        }
        Ok(page)
    }

    /// Updates after local `after_serial`, oldest first, at most `limit`.
    pub fn updates(
        &self,
        seal_key: &hub_crypto::WebxdcStorageKey,
        account: AccountId,
        instance: &WebxdcInstanceId,
        after_serial: u64,
        limit: usize,
    ) -> Result<Vec<WebxdcUpdate>, WebxdcStateError> {
        if limit == 0 || limit > WEBXDC_UPDATE_PAGE {
            return Err(WebxdcStateError::InvalidLimit);
        }
        let mut updates = Vec::new();
        let mut unreadable = Vec::new();
        {
            let read = self.store.database().begin_read()?;
            let table = read.open_table(schema::WEBXDC_UPDATES)?;
            let prefix = update_prefix(account, instance);
            let start = update_key(account, instance, after_serial.saturating_add(1));
            for entry in table.range::<&[u8]>(start.as_slice()..)? {
                let (key, value) = entry?;
                if !key.value().starts_with(&prefix) {
                    break;
                }
                // HUNT-apps-3: one row that no longer opens is quarantined on its own; the
                // others still deliver.
                match decode_update(value.value(), seal_key, account, instance) {
                    Ok(update) => updates.push(update),
                    Err(_) => unreadable.push(key.value().to_vec()),
                }
                if updates.len() == limit {
                    break;
                }
            }
        }
        if !unreadable.is_empty() {
            let write = crate::durable_write(&self.store.database())?;
            quarantine_update_rows_in_write(&write, account, instance, &unreadable)?;
            write.commit()?;
        }
        Ok(updates)
    }

    /// The updates waiting for this instance's DM, oldest arrival first. Diagnostic and
    /// test use; the replay runs inside the instance insert.
    pub fn pending_updates(
        &self,
        seal_key: &hub_crypto::WebxdcStorageKey,
        account: AccountId,
        instance: &WebxdcInstanceId,
    ) -> Result<Vec<WebxdcPendingUpdate>, WebxdcStateError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::WEBXDC_PENDING_UPDATES)?;
        let mut updates = Vec::new();
        for entry in table.range::<&[u8]>(account.as_bytes().as_slice()..)? {
            let (key, value) = entry?;
            if !key.value().starts_with(account.as_bytes()) {
                break;
            }
            if pending_key_instance(key.value()) == Some(*instance)
                && let Ok(update) = decode_pending(value.value(), seal_key, account, instance)
            {
                updates.push(update);
            }
        }
        updates.sort_by_key(|update| {
            (
                update.received_at_ms,
                update.author_account,
                update.author_device,
                update.author_serial,
            )
        });
        Ok(updates)
    }

    /// The causal set a new update from this device is authored against: the newest author
    /// serial this device holds for each of the [`WEBXDC_MAX_SEEN`] author devices it heard
    /// from most recently, newest first. One point read, however many devices ever wrote
    /// (cost item, hunt 2026-11-21).
    pub fn cursors(
        &self,
        account: AccountId,
        instance: &WebxdcInstanceId,
    ) -> Result<Vec<WebxdcSeen>, WebxdcStateError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::WEBXDC_RECENT_AUTHORS)?;
        let Some(value) = table.get(update_prefix(account, instance).as_slice())? else {
            return Ok(Vec::new());
        };
        Ok(decode_recent_authors(value.value()).unwrap_or_default())
    }

    /// This account's device `author_device`'s share of the instance (YI-2): the checkpoint its
    /// next update names, and how much of the share its live rows hold. A local author is
    /// refused before anything is signed when [`WebxdcOwnShare::admits`] says no, and a host
    /// shows [`WebxdcOwnShare::state`] so its person learns the Yapp is filling before any
    /// update is refused.
    pub fn own_share(
        &self,
        account: AccountId,
        instance: &WebxdcInstanceId,
        author_device: DeviceId,
    ) -> Result<WebxdcOwnShare, WebxdcStateError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::WEBXDC_UPDATE_USAGE)?;
        let share_key = cursor_key(account, instance, account, author_device);
        let share = match table.get(share_key.as_slice())? {
            Some(value) => AuthorShare::decode(value.value())?,
            None => AuthorShare::default(),
        };
        Ok(WebxdcOwnShare {
            checkpoint: share.checkpoint,
            charged: share.charged,
            past_edge: share.edge != 0,
        })
    }

    /// Insert an instance record unless this device already holds the instance.
    pub fn insert_instance(
        &self,
        key: &hub_crypto::WebxdcStorageKey,
        record: &WebxdcInstance,
    ) -> Result<bool, WebxdcStateError> {
        let write = crate::durable_write(&self.store.database())?;
        let inserted = insert_instance_in_write(&write, key, record)?;
        write.commit()?;
        Ok(inserted)
    }

    /// Webxdc S6: write an app room's instance row for its current pin. A row of the same
    /// state epoch (the same `lane_id`) keeps its updates, sequences and counters and takes the
    /// pin's bundle, name, icon and mode (an upgrade; its carried state stays
    /// as it was); otherwise the row is new. Returns the row now held and whether it is new.
    /// `record.place` must be an [`WebxdcPlace::AppRoom`].
    pub fn put_app_room_instance(
        &self,
        key: &hub_crypto::WebxdcStorageKey,
        record: &WebxdcInstance,
    ) -> Result<(WebxdcInstance, bool), WebxdcStateError> {
        let WebxdcPlace::AppRoom { lane_id, .. } = record.place else {
            return Err(WebxdcStateError::UnknownInstance);
        };
        if !record.is_bound_to_place() {
            return Err(WebxdcStateError::UnknownInstance);
        }
        let write = crate::durable_write(&self.store.database())?;
        let held = match instance_in_write(&write, record.account, &record.instance)? {
            Some(mut held) => {
                let same_epoch = matches!(
                    held.place,
                    WebxdcPlace::AppRoom { lane_id: kept, .. } if kept == lane_id
                );
                if !same_epoch {
                    return Err(WebxdcStateError::UnknownInstance);
                }
                held.place = record.place;
                held.created_by = record.created_by;
                held.manifest_name = hub_core::webxdc::display_safe(&record.manifest_name);
                held.icon_hash = record.icon_hash;
                held.bundle_hash = record.bundle_hash;
                held.bundle = record.bundle.clone();
                held.mode.mode = record.mode.mode;
                held.mode.needs_newer_app |= record.mode.needs_newer_app;
                write.open_table(schema::WEBXDC_INSTANCES)?.insert(
                    instance_key(record.account, &record.instance).as_slice(),
                    encode_instance(&held)?.as_slice(),
                )?;
                (held, false)
            }
            None => {
                if !insert_instance_in_write(&write, key, record)? {
                    return Err(WebxdcStateError::UnknownInstance);
                }
                (record.clone(), true)
            }
        };
        write.commit()?;
        Ok(held)
    }

    /// Webxdc S6r2: notes that this device opened the app room `channel_id` of `room_id`, so
    /// sync pulls its writer lanes from now on, also after a restart. Idempotent.
    pub fn mark_app_room_opened(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
    ) -> Result<(), WebxdcStateError> {
        let key = app_room_key(room_id, channel_id);
        {
            let read = self.store.database().begin_read()?;
            if read
                .open_table(schema::WEBXDC_OPENED_APP_ROOMS)?
                .get(key.as_slice())?
                .is_some()
            {
                return Ok(());
            }
        }
        let write = crate::durable_write(&self.store.database())?;
        write
            .open_table(schema::WEBXDC_OPENED_APP_ROOMS)?
            .insert(key.as_slice(), [].as_slice())?;
        write.commit()?;
        Ok(())
    }

    /// ADR 0069: marks `instance` as sent by this exact device, which alone hosts it. Only the
    /// send path calls this; a row that sync wrote never gets the mark.
    pub fn mark_hosted(
        &self,
        account: AccountId,
        instance: &WebxdcInstanceId,
    ) -> Result<(), WebxdcStateError> {
        let write = crate::durable_write(&self.store.database())?;
        write
            .open_table(schema::WEBXDC_HOSTED_INSTANCES)?
            .insert(instance_key(account, instance).as_slice(), [].as_slice())?;
        write.commit()?;
        Ok(())
    }

    /// ADR 0069: whether this exact device sent `instance` (one point read).
    pub fn is_hosted(
        &self,
        account: AccountId,
        instance: &WebxdcInstanceId,
    ) -> Result<bool, WebxdcStateError> {
        let read = self.store.database().begin_read()?;
        Ok(read
            .open_table(schema::WEBXDC_HOSTED_INSTANCES)?
            .get(instance_key(account, instance).as_slice())?
            .is_some())
    }

    /// Webxdc S6r2: whether this device opened the app room (one point read).
    pub fn app_room_opened(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
    ) -> Result<bool, WebxdcStateError> {
        let read = self.store.database().begin_read()?;
        Ok(read
            .open_table(schema::WEBXDC_OPENED_APP_ROOMS)?
            .get(app_room_key(room_id, channel_id).as_slice())?
            .is_some())
    }

    /// Webxdc S6r2: forgets the opened mark of one app room, or of every app room of
    /// `room_id` when `channel_id` is `None` (the Space was left), in one write.
    pub fn forget_app_rooms_opened(
        &self,
        room_id: RoomId,
        channel_id: Option<RoomChannelId>,
    ) -> Result<(), WebxdcStateError> {
        let write = crate::durable_write(&self.store.database())?;
        {
            let mut table = write.open_table(schema::WEBXDC_OPENED_APP_ROOMS)?;
            match channel_id {
                Some(channel_id) => {
                    table.remove(app_room_key(room_id, channel_id).as_slice())?;
                }
                None => {
                    let start = app_room_key(room_id, RoomChannelId::from_bytes([0; 32]));
                    let end = app_room_key(room_id, RoomChannelId::from_bytes([0xff; 32]));
                    table.retain_in(start.as_slice()..=end.as_slice(), |_, _| false)?;
                }
            }
        }
        write.commit()?;
        Ok(())
    }

    /// Accept one update from a verified author. The author's account and device
    /// must be those of the instance's two participants; the caller has already
    /// verified the packet or lane signature that named them. `signed_at_ms` is a friend
    /// packet's signed time, which a remote author's DM pace is judged on; `None` for an
    /// update that is not paced here (this account's own, a lane's). The update names no
    /// checkpoint; the product's receipts go through the friend packet, lane and history copy
    /// paths, which carry the one the body signed.
    #[allow(clippy::too_many_arguments)]
    pub fn append_update(
        &self,
        key: &hub_crypto::WebxdcStorageKey,
        account: AccountId,
        instance: &WebxdcInstanceId,
        author_account: AccountId,
        author_device: DeviceId,
        author_serial: u64,
        payload: Vec<u8>,
        summary: String,
        seen: Vec<WebxdcSeen>,
        received_at_ms: u64,
        signed_at_ms: Option<u64>,
    ) -> Result<WebxdcUpdateOutcome, WebxdcStateError> {
        let write = crate::durable_write(&self.store.database())?;
        let outcome = append_update_in_write(
            &write,
            key,
            account,
            instance,
            author_account,
            author_device,
            author_serial,
            payload,
            summary,
            seen,
            0,
            received_at_ms,
            signed_at_ms,
        )?;
        // Review 5.2: a judged friend update may be the predecessor its successors wait for.
        if signed_at_ms.is_some()
            && !matches!(outcome, WebxdcUpdateOutcome::Pending)
            && let Some(record) = instance_in_write(&write, account, instance)?
        {
            replay_pending_updates(&write, key, &record, received_at_ms)?;
        }
        write.commit()?;
        Ok(outcome)
    }

    /// Webxdc S5: apply channel lane updates of a channel instance, every one of a sync pass
    /// in one write (cost item, hunt 2026-11-21), as [`Self::append_update`] does for one.
    /// The caller has checked that the channel admitted each with effect and decrypted it;
    /// the author is the lane's signed author. A second apply of the same update is a
    /// duplicate. Returns one outcome per update, in order.
    pub fn apply_lane_updates(
        &self,
        key: &hub_crypto::WebxdcStorageKey,
        account: AccountId,
        instance: &WebxdcInstanceId,
        updates: &[WebxdcLaneUpdate],
    ) -> Result<Vec<WebxdcUpdateOutcome>, WebxdcStateError> {
        if updates.is_empty() {
            return Ok(Vec::new());
        }
        let write = crate::durable_write(&self.store.database())?;
        let Some(record) = instance_in_write(&write, account, instance)? else {
            return Ok(vec![WebxdcUpdateOutcome::UnknownInstance; updates.len()]);
        };
        if !record.is_lane() {
            return Ok(vec![WebxdcUpdateOutcome::UnknownInstance; updates.len()]);
        }
        let mut outcomes = Vec::with_capacity(updates.len());
        for lane in updates {
            let update = &lane.update;
            outcomes.push(if update.instance == *instance {
                append_update_in_write(
                    &write,
                    key,
                    account,
                    instance,
                    lane.author_account,
                    lane.author_device,
                    update.serial,
                    update.payload.as_slice().to_vec(),
                    update.summary.as_str().to_owned(),
                    update.seen.as_slice().to_vec(),
                    update.checkpoint(),
                    lane.signed_at_ms,
                    None,
                )?
            } else {
                WebxdcUpdateOutcome::UnknownInstance
            });
        }
        write.commit()?;
        Ok(outcomes)
    }

    /// Webxdc S5: the next author sequence of `device` in a channel instance, taken in one
    /// write: an update signed with it and then lost is never reissued, and an instance row
    /// written again (after its message was resolved anew) never goes below what the device
    /// already wrote there, as its materialized updates show (review M2). The accepted update
    /// `accepted`, when given, notes the sequence in the same write, so a start after a crash
    /// can tell whether it was published ([`Self::own_lane_update_landed`]).
    pub fn take_lane_sequence(
        &self,
        account: AccountId,
        instance: &WebxdcInstanceId,
        device: DeviceId,
        accepted: Option<u64>,
    ) -> Result<u64, WebxdcStateError> {
        let write = crate::durable_write(&self.store.database())?;
        let mut record = instance_in_write(&write, account, instance)?
            .ok_or(WebxdcStateError::UnknownInstance)?;
        if !record.is_lane() {
            return Err(WebxdcStateError::UnknownInstance);
        }
        let written = write
            .open_table(schema::WEBXDC_UPDATE_CURSORS)?
            .get(cursor_key(account, instance, account, device).as_slice())?
            .map(|value| {
                <[u8; 8]>::try_from(value.value())
                    .map(u64::from_be_bytes)
                    .map_err(|_| WebxdcStateError::Corrupt("update cursor is invalid"))
            })
            .transpose()?
            .unwrap_or(0);
        let sequence = record.next_sequence.max(written.saturating_add(1));
        record.next_sequence = sequence
            .checked_add(1)
            .ok_or(WebxdcStateError::Corrupt("mini app sequence is exhausted"))?;
        write.open_table(schema::WEBXDC_INSTANCES)?.insert(
            instance_key(account, instance).as_slice(),
            encode_instance(&record)?.as_slice(),
        )?;
        if let Some(seq) = accepted {
            outgoing::mark_accepted_in_write(&write, account, instance, seq, sequence)?;
        }
        write.commit()?;
        Ok(sequence)
    }

    /// Webxdc S5: delete a channel instance whose message is gone, with everything it holds
    /// and no tombstone (the message cannot come back). Returns whether it existed.
    pub fn forget_instance(
        &self,
        account: AccountId,
        instance: &WebxdcInstanceId,
    ) -> Result<bool, WebxdcStateError> {
        let write = crate::durable_write(&self.store.database())?;
        let existed = delete_instance_in_write(&write, account, instance)?;
        write.commit()?;
        Ok(existed)
    }

    /// YI-2 (review): brings `instance`'s purge markers to the Space's purges in one write --
    /// `lifted` markers removed, `added` purges applied ([`purge_author_updates_in_write`]) -- and
    /// records `fingerprint` as followed in that same write, so an instance quarantined and
    /// rebuilt meanwhile is never taken as following purges it holds no marker of. Nothing is
    /// written for an instance this device does not hold. Returns whether the instance's log
    /// must be judged again: a marker was lifted, or a purge removed an update (freeing its
    /// author's share); a purge that touched nothing requeues nothing. A requeue is owed in the
    /// same write (the fingerprint row carries it) until [`Self::author_purges_requeued`] clears
    /// it, so a crash or error before the requeue finished requeues on the next pass.
    #[allow(clippy::type_complexity)]
    pub fn follow_author_purges(
        &self,
        seal_key: &hub_crypto::WebxdcStorageKey,
        account: AccountId,
        instance: &WebxdcInstanceId,
        lifted: &[(AccountId, RoomOperationId)],
        added: &[(AccountId, RoomOperationId, u64, u64)],
        fingerprint: [u8; 32],
    ) -> Result<bool, WebxdcStateError> {
        let write = crate::durable_write(&self.store.database())?;
        if instance_in_write(&write, account, instance)?.is_none() {
            return Ok(false);
        }
        let fingerprint_key = update_prefix(account, instance);
        let mut requeue = write
            .open_table(schema::WEBXDC_AUTHOR_PURGES)?
            .get(fingerprint_key.as_slice())?
            .is_some_and(|row| row.value().len() == REQUEUE_OWED_BYTES);
        for (author, purge) in lifted {
            requeue |= lift_author_purge_in_write(&write, account, instance, *author, *purge)?;
        }
        for (author, purge, since, cutoff) in added {
            let removed = purge_author_updates_in_write(
                &write, seal_key, account, instance, *author, *purge, *since, *cutoff,
            )?;
            requeue |= removed.is_some_and(|removed| removed > 0);
        }
        let mut row = fingerprint.to_vec();
        if requeue {
            row.push(1);
        }
        write
            .open_table(schema::WEBXDC_AUTHOR_PURGES)?
            .insert(fingerprint_key.as_slice(), row.as_slice())?;
        write.commit()?;
        Ok(requeue)
    }

    /// Clears the requeue [`Self::follow_author_purges`] owed for `fingerprint`, once the
    /// instance's log was queued again; a row changed since stays as it is.
    pub fn author_purges_requeued(
        &self,
        account: AccountId,
        instance: &WebxdcInstanceId,
        fingerprint: [u8; 32],
    ) -> Result<(), WebxdcStateError> {
        let write = crate::durable_write(&self.store.database())?;
        {
            let mut table = write.open_table(schema::WEBXDC_AUTHOR_PURGES)?;
            let key = update_prefix(account, instance);
            let owed = table.get(key.as_slice())?.is_some_and(|row| {
                let row = row.value();
                row.len() == REQUEUE_OWED_BYTES && row[..32] == fingerprint
            });
            if owed {
                table.insert(key.as_slice(), fingerprint.as_slice())?;
            }
        }
        write.commit()?;
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
fn purge_author_updates_in_write(
    write: &redb::WriteTransaction,
    seal_key: &hub_crypto::WebxdcStorageKey,
    account: AccountId,
    instance: &WebxdcInstanceId,
    author_account: AccountId,
    purge: RoomOperationId,
    since_ms: u64,
    cutoff_ms: u64,
) -> Result<Option<u64>, WebxdcStateError> {
    let Some(record) = instance_in_write(write, account, instance)? else {
        return Ok(None);
    };
    let mut window = [0_u8; 16];
    window[..8].copy_from_slice(&since_ms.to_be_bytes());
    window[8..].copy_from_slice(&cutoff_ms.to_be_bytes());
    {
        let mut purges = write.open_table(schema::WEBXDC_AUTHOR_PURGES)?;
        purges.insert(
            author_purge_key(account, instance, author_account, purge).as_slice(),
            window.as_slice(),
        )?;
        // The markers changed: they follow no fingerprint until the caller marks one.
        purges.remove(update_prefix(account, instance).as_slice())?;
    }
    let prefix = author_purge_prefix(account, instance, author_account);
    // (author index key, local serial, charge, whether it goes)
    let mut entries = Vec::new();
    {
        let authors = write.open_table(schema::WEBXDC_UPDATE_AUTHORS)?;
        let updates = write.open_table(schema::WEBXDC_UPDATES)?;
        for entry in authors.range::<&[u8]>(prefix.as_slice()..)? {
            let (row_key, entry_value) = entry?;
            if !row_key.value().starts_with(&prefix) {
                break;
            }
            let (local_serial, charge) = decode_author_entry(entry_value.value())?;
            // A row that no longer opens is left as it is.
            let goes = updates
                .get(update_key(account, instance, local_serial).as_slice())?
                .and_then(|row| decode_update(row.value(), seal_key, account, instance).ok())
                .is_some_and(|update| (since_ms..=cutoff_ms).contains(&update.signed_at_ms));
            entries.push((row_key.value().to_vec(), local_serial, charge, goes));
        }
    }
    let mut removed = 0_u64;
    {
        let mut updates = write.open_table(schema::WEBXDC_UPDATES)?;
        let mut authors = write.open_table(schema::WEBXDC_UPDATE_AUTHORS)?;
        for (row_key, local_serial, _, _) in entries.iter().filter(|entry| entry.3) {
            updates.remove(update_key(account, instance, *local_serial).as_slice())?;
            authors.remove(row_key.as_slice())?;
            removed = removed.saturating_add(1);
        }
    }
    if let Some(peer) = record.dm_peer() {
        for (_, local_serial, _, _) in entries.iter().filter(|entry| entry.3) {
            crate::message_archive::remove_app_update_in_write(
                write,
                account,
                peer,
                *instance,
                *local_serial,
            )
            .map_err(|_| {
                WebxdcStateError::Corrupt("mini app update history row could not be removed")
            })?;
        }
    }
    // Each touched author device's share again from what it keeps; the index key ends with
    // the device's share key and the 8-byte author sequence.
    let mut kept: std::collections::BTreeMap<Vec<u8>, (u64, u64)> =
        std::collections::BTreeMap::new();
    let mut touched = std::collections::BTreeSet::new();
    for (row_key, _, charge, goes) in &entries {
        let split = row_key
            .len()
            .checked_sub(8)
            .ok_or(WebxdcStateError::Corrupt(
                "update author index key is invalid",
            ))?;
        let share_key = row_key[..split].to_vec();
        let sequence = u64::from_be_bytes(
            row_key[split..]
                .try_into()
                .map_err(|_| WebxdcStateError::Corrupt("update author index key is invalid"))?,
        );
        if *goes {
            touched.insert(share_key);
        } else {
            let held = kept.entry(share_key).or_default();
            held.0 = held.0.saturating_add(*charge);
            held.1 = held.1.max(sequence);
        }
    }
    for share_key in touched {
        let (charged, highest) = kept.get(&share_key).copied().unwrap_or_default();
        let checkpoint = author_share_in_write(write, &share_key)?.checkpoint;
        write_author_share_in_write(
            write,
            &share_key,
            AuthorShare {
                charged,
                highest,
                edge: 0,
                checkpoint,
            },
        )?;
    }
    Ok(Some(removed))
}

/// An instance's fingerprint row while the requeue its purges' change owes is not done yet:
/// the fingerprint and one flag byte. A row of only the fingerprint owes nothing.
const REQUEUE_OWED_BYTES: usize = 33;

/// The removal of a purge marker (the purge was voided), for [`WebxdcStateRepository::follow_author_purges`].
fn lift_author_purge_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    instance: &WebxdcInstanceId,
    author_account: AccountId,
    purge: RoomOperationId,
) -> Result<bool, WebxdcStateError> {
    let mut purges = write.open_table(schema::WEBXDC_AUTHOR_PURGES)?;
    let lifted = purges
        .remove(author_purge_key(account, instance, author_account, purge).as_slice())?
        .is_some();
    if lifted {
        // The markers changed: they follow no fingerprint until the caller marks one.
        purges.remove(update_prefix(account, instance).as_slice())?;
    }
    Ok(lifted)
}

impl WebxdcStateRepository<'_> {
    /// YI-2 moderation: every purge marker of `instance`, as (author, purge, since, cutoff).
    pub fn author_purges(
        &self,
        account: AccountId,
        instance: &WebxdcInstanceId,
    ) -> Result<Vec<(AccountId, RoomOperationId, u64, u64)>, WebxdcStateError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::WEBXDC_AUTHOR_PURGES)?;
        let prefix = update_prefix(account, instance);
        let mut purges = Vec::new();
        for entry in table.range::<&[u8]>(prefix.as_slice()..)? {
            let (key, value) = entry?;
            let key = key.value();
            if !key.starts_with(&prefix) {
                break;
            }
            // The instance's own row is the fingerprint of the purges it follows.
            if key.len() == prefix.len() {
                continue;
            }
            let ids = <[u8; 64]>::try_from(&key[prefix.len()..])
                .map_err(|_| WebxdcStateError::Corrupt("author purge key is invalid"))?;
            let mut author = [0_u8; 32];
            let mut purge = [0_u8; 32];
            author.copy_from_slice(&ids[..32]);
            purge.copy_from_slice(&ids[32..]);
            let (since, cutoff) = decode_purge_window(value.value())?;
            purges.push((
                AccountId::from_bytes(author),
                RoomOperationId::from_bytes(purge),
                since,
                cutoff,
            ));
        }
        Ok(purges)
    }

    /// YI-2 moderation: whether `instance`'s purge markers were last brought to the purges whose
    /// fingerprint is `fingerprint`. One point read. The row goes with the instance's markers,
    /// so a rebuilt instance is brought to its purges again, and every marker change drops it
    /// in the same write, so markers a pass left half changed are never taken as settled.
    pub fn author_purges_follow(
        &self,
        account: AccountId,
        instance: &WebxdcInstanceId,
        fingerprint: &[u8; 32],
    ) -> Result<bool, WebxdcStateError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::WEBXDC_AUTHOR_PURGES)?;
        let held = table.get(update_prefix(account, instance).as_slice())?;
        Ok(held.is_some_and(|value| value.value() == fingerprint.as_slice()))
    }

    /// Y7 (review 5.10): marks the instance as needing a newer Yappers: an update, or its
    /// mode, names something this build cannot read. Idempotent.
    pub fn mark_needs_newer_app(
        &self,
        account: AccountId,
        instance: &WebxdcInstanceId,
    ) -> Result<(), WebxdcStateError> {
        let write = crate::durable_write(&self.store.database())?;
        if let Some(mut record) = instance_in_write(&write, account, instance)?
            && !record.mode.needs_newer_app
        {
            record.mode.needs_newer_app = true;
            write.open_table(schema::WEBXDC_INSTANCES)?.insert(
                instance_key(account, instance).as_slice(),
                encode_instance(&record)?.as_slice(),
            )?;
        }
        write.commit()?;
        Ok(())
    }

    /// Compaction (Yapps contract 4.1, 4.2): inserts `payload`, the carried state the instance
    /// starts from, as its first update -- authored as the carry's author account and device,
    /// author sequence 0, flagged `carry` -- and marks the carry applied, in one write. The
    /// caller checked the blob's hash and size. Nothing else may be stored before it: an
    /// instance that already holds updates, or whose carry is applied, is left as it is.
    /// Returns whether it inserted.
    pub fn apply_carry(
        &self,
        key: &hub_crypto::WebxdcStorageKey,
        account: AccountId,
        instance: &WebxdcInstanceId,
        payload: Vec<u8>,
        received_at_ms: u64,
    ) -> Result<bool, WebxdcStateError> {
        let write = crate::durable_write(&self.store.database())?;
        let Some(mut record) = instance_in_write(&write, account, instance)? else {
            return Ok(false);
        };
        let Some(carry) = record.mode.carry.filter(|carry| !carry.applied) else {
            return Ok(false);
        };
        if payload.len() as u64 != carry.size || *blake3::hash(&payload).as_bytes() != carry.hash {
            return Err(WebxdcStateError::InvalidUpdate);
        }
        // Every stored row took a local serial, so a first serial still due means none is held.
        if record.next_serial != 1 {
            return Ok(false);
        }
        let update = WebxdcUpdate {
            local_serial: 1,
            author_account: carry.author_account,
            author_device: carry.author_device,
            author_serial: 0,
            payload,
            summary: String::new(),
            seen: Vec::new(),
            received_at_ms,
            carry: true,
            signed_at_ms: received_at_ms,
            checkpoint: 0,
        };
        // The carry is the state blob, not an update payload: it is bounded by its own cap
        // (`APP_CARRY_MAX_BYTES`), not by the update's, and takes no author device's share.
        let row = encode_update(&update, key, account, instance)?;
        write
            .open_table(schema::WEBXDC_UPDATES)?
            .insert(update_key(account, instance, 1).as_slice(), row.as_slice())?;
        record.next_serial = 2;
        record.mode.carry = Some(WebxdcCarry {
            applied: true,
            ..carry
        });
        write.open_table(schema::WEBXDC_INSTANCES)?.insert(
            instance_key(account, instance).as_slice(),
            encode_instance(&record)?.as_slice(),
        )?;
        // The updates that waited for the carry apply now, after it.
        replay_pending_updates(&write, key, &record, received_at_ms)?;
        write.commit()?;
        Ok(true)
    }

    /// Remember the newest local serial the open app view has received.
    pub fn mark_seen(
        &self,
        account: AccountId,
        instance: &WebxdcInstanceId,
        serial: u64,
    ) -> Result<(), WebxdcStateError> {
        let write = crate::durable_write(&self.store.database())?;
        mark_seen_in_write(&write, account, instance, serial)?;
        write.commit()?;
        Ok(())
    }

    /// Apply one update a DM history entry copied (a sibling's log, the sibling mailbox
    /// carrier, or a friend's history share), with its original author, device and signed
    /// time (Yapps lane 2). The caller checked the author is this account or the
    /// conversation's peer; a peer's update is paced on its signed time, dropped when this
    /// account blocked the peer at that time, and deduped on the original author device and
    /// sequence, whoever served it.
    pub fn apply_copied_update(
        &self,
        key: &hub_crypto::WebxdcStorageKey,
        account: AccountId,
        entry: &hub_core::dm_history::DmHistoryAppUpdate,
        admitted_at_ms: u64,
    ) -> Result<WebxdcUpdateOutcome, WebxdcStateError> {
        let write = crate::durable_write(&self.store.database())?;
        let outcome = apply_copied_update_in_write(&write, key, account, entry, admitted_at_ms)?;
        write.commit()?;
        Ok(outcome)
    }

    /// "Remove from this chat" (review M2): delete the instance, its updates, its indexes
    /// and its storage row, and leave a tombstone, so a re-delivered instance message (a
    /// sibling's history copy, a share copy, a repair) never recreates the app with a reset
    /// sequence and a later update for it is dropped. The tombstone goes with the message.
    pub fn remove_instance(
        &self,
        account: AccountId,
        instance: &WebxdcInstanceId,
    ) -> Result<bool, WebxdcStateError> {
        let write = crate::durable_write(&self.store.database())?;
        let Some(record) = instance_in_write(&write, account, instance)? else {
            return Ok(false);
        };
        // Review 5.8: an app room's instance follows the pin and its whole lane log; removing
        // it on one device would only start it fresh with reused sequences. It is refused.
        if matches!(record.place, WebxdcPlace::AppRoom { .. }) {
            return Err(WebxdcStateError::AppRoomNotRemovable);
        }
        delete_instance_in_write(&write, account, instance)?;
        let key = instance_key(account, instance);
        match record.place {
            WebxdcPlace::Dm {
                message_delivery_id,
                ..
            } => {
                write
                    .open_table(schema::WEBXDC_REMOVED_INSTANCES)?
                    .insert(key.as_slice(), message_delivery_id.as_bytes().as_slice())?;
                // The message index stays, so deleting the instance message finds the
                // tombstone.
                write.open_table(schema::WEBXDC_INSTANCE_MESSAGES)?.insert(
                    message_key(account, message_delivery_id).as_slice(),
                    instance.as_slice(),
                )?;
            }
            // Reopening a channel message's card must not bring the app back: the
            // tombstone names the create.
            WebxdcPlace::Channel {
                create_operation_id,
                ..
            } => {
                write
                    .open_table(schema::WEBXDC_REMOVED_INSTANCES)?
                    .insert(key.as_slice(), create_operation_id.as_bytes().as_slice())?;
            }
            WebxdcPlace::AppRoom { .. } => {}
        }
        write.commit()?;
        Ok(true)
    }

    /// Delete `account`'s waiting updates past their TTL at `now_ms`, in one write: the
    /// mailbox retention turn runs it at start and on its timer, so a row never waits for its
    /// instance to be touched again. Returns how many rows went.
    pub fn sweep_expired_pending(
        &self,
        account: AccountId,
        now_ms: u64,
    ) -> Result<usize, WebxdcStateError> {
        // The turn runs often and the buffer is usually empty: look before a durable write.
        {
            let read = self.store.database().begin_read()?;
            let table = read.open_table(schema::WEBXDC_PENDING_UPDATES)?;
            let mut due = false;
            for entry in table.range::<&[u8]>(account.as_bytes().as_slice()..)? {
                let (key, value) = entry?;
                if !key.value().starts_with(account.as_bytes()) {
                    break;
                }
                if pending_expired(value.value(), now_ms) {
                    due = true;
                    break;
                }
            }
            if !due {
                return Ok(0);
            }
        }
        let write = crate::durable_write(&self.store.database())?;
        let swept = sweep_pending_in_write(&write, account, now_ms, |_| true)?;
        write.commit()?;
        Ok(swept)
    }

    /// Delete the instance whose message is `delivery`: the delete cascade.
    pub fn delete_for_message(
        &self,
        account: AccountId,
        delivery: DeliveryId,
    ) -> Result<Option<WebxdcInstanceId>, WebxdcStateError> {
        let write = crate::durable_write(&self.store.database())?;
        let removed = delete_for_message_in_write(&write, account, delivery)?;
        write.commit()?;
        Ok(removed)
    }
}

/// Read one instance inside `write`. A row that no longer decodes is quarantined with
/// every row it owns and reads as absent (HUNT-apps-4/5).
pub(crate) fn instance_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    instance: &WebxdcInstanceId,
) -> Result<Option<WebxdcInstance>, WebxdcStateError> {
    let decoded = write
        .open_table(schema::WEBXDC_INSTANCES)?
        .get(instance_key(account, instance).as_slice())?
        .map(|value| decode_instance(value.value()));
    match decoded {
        None => Ok(None),
        Some(Ok(record)) => Ok(Some(record)),
        Some(Err(error)) => {
            tracing::warn!(?error, "an unreadable mini app row starts fresh");
            quarantine_instance_in_write(write, account, instance)?;
            Ok(None)
        }
    }
}

/// HUNT-apps-4: drop an instance whose own row no longer decodes, with the rows under its key
/// (updates, the author index, the author shares, the recent-author row, storage). Its place
/// builds it again on the next open (a channel message, an app room pin); a DM's app is gone
/// from this device.
/// History rows that named its updates are skipped when served. The per-device cursors stay:
/// a lane row built again never reissues a sequence this device already signed (HUNT-apps-7b,
/// [`WebxdcStateRepository::take_lane_sequence`]).
fn quarantine_instance_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    instance: &WebxdcInstanceId,
) -> Result<(), WebxdcStateError> {
    let prefix = update_prefix(account, instance);
    for table in [
        schema::WEBXDC_UPDATES,
        schema::WEBXDC_UPDATE_AUTHORS,
        schema::WEBXDC_UPDATE_USAGE,
        schema::WEBXDC_AUTHOR_PURGES,
        schema::WEBXDC_RECENT_AUTHORS,
    ] {
        let mut table = write.open_table(table)?;
        let keys = table
            .range::<&[u8]>(prefix.as_slice()..)?
            .map(|entry| entry.map(|(key, _)| key.value().to_vec()))
            .take_while(|key| key.as_ref().map_or(true, |key| key.starts_with(&prefix)))
            .collect::<Result<Vec<_>, _>>()?;
        for key in keys {
            table.remove(key.as_slice())?;
        }
    }
    write
        .open_table(schema::WEBXDC_INSTANCES)?
        .remove(instance_key(account, instance).as_slice())?;
    forget_activity_in_write(write, account, instance)?;
    let instance_hex = data_encoding::HEXLOWER.encode(instance);
    write
        .open_table(schema::WEBXDC_STORAGE)?
        .remove(crate::webxdc_storage::row_key(account, &instance_hex).as_slice())?;
    Ok(())
}

/// HUNT-apps-3: drop update rows of `instance` that no longer open, and count them. Their
/// author index entries stay, so a re-delivery of the same update is judged a duplicate and
/// a lost sequence is never reissued to another body.
fn quarantine_update_rows_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    instance: &WebxdcInstanceId,
    keys: &[Vec<u8>],
) -> Result<(), WebxdcStateError> {
    {
        let mut table = write.open_table(schema::WEBXDC_UPDATES)?;
        for key in keys {
            table.remove(key.as_slice())?;
        }
    }
    if let Some(mut record) = instance_in_write(write, account, instance)? {
        let dropped = u32::try_from(keys.len()).unwrap_or(u32::MAX);
        record.dropped_updates = record.dropped_updates.saturating_add(dropped);
        write.open_table(schema::WEBXDC_INSTANCES)?.insert(
            instance_key(account, instance).as_slice(),
            encode_instance(&record)?.as_slice(),
        )?;
    }
    Ok(())
}

/// The recent-author row: version, then the entries newest first.
fn encode_recent_authors(entries: &[WebxdcSeen]) -> Result<Vec<u8>, WebxdcStateError> {
    let encoded = postcard::to_allocvec(entries)
        .map_err(|_| WebxdcStateError::Corrupt("recent author row could not be encoded"))?;
    let mut row = Vec::with_capacity(1 + encoded.len());
    row.push(ROW_VERSION);
    row.extend_from_slice(&encoded);
    Ok(row)
}

fn decode_recent_authors(row: &[u8]) -> Result<Vec<WebxdcSeen>, WebxdcStateError> {
    let corrupt = WebxdcStateError::Corrupt("recent author row does not decode");
    let (version, encoded) = row
        .split_first()
        .ok_or(WebxdcStateError::Corrupt("recent author row is empty"))?;
    if *version != ROW_VERSION {
        return Err(corrupt);
    }
    let entries: Vec<WebxdcSeen> = postcard::from_bytes(encoded).map_err(|_| corrupt)?;
    if entries.len() > WEBXDC_MAX_SEEN {
        return Err(WebxdcStateError::Corrupt("recent author row is too long"));
    }
    Ok(entries)
}

/// Move `entry`'s author device to the front of the instance's recent-author row with the
/// newest serial this device holds of it, keeping at most [`WEBXDC_MAX_SEEN`].
fn note_recent_author_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    instance: &WebxdcInstanceId,
    entry: WebxdcSeen,
) -> Result<(), WebxdcStateError> {
    let key = update_prefix(account, instance);
    let mut table = write.open_table(schema::WEBXDC_RECENT_AUTHORS)?;
    let mut entries = table
        .get(key.as_slice())?
        .map(|value| decode_recent_authors(value.value()).unwrap_or_default())
        .unwrap_or_default();
    let serial = entries
        .iter()
        .find(|held| held.account == entry.account && held.device == entry.device)
        .map_or(entry.serial, |held| held.serial.max(entry.serial));
    entries.retain(|held| held.account != entry.account || held.device != entry.device);
    entries.insert(0, WebxdcSeen { serial, ..entry });
    entries.truncate(WEBXDC_MAX_SEEN);
    table.insert(key.as_slice(), encode_recent_authors(&entries)?.as_slice())?;
    Ok(())
}

/// Insert `record` unless the instance already exists; the first message that
/// created the instance wins.
pub(crate) fn insert_instance_in_write(
    write: &redb::WriteTransaction,
    key: &hub_crypto::WebxdcStorageKey,
    record: &WebxdcInstance,
) -> Result<bool, WebxdcStateError> {
    insert_instance_in_write_at(write, key, record, hub_core::time::unix_now_ms_saturating())
}

/// The instance insert with the caller's clock, so a test can prove a waiting update's TTL.
pub(crate) fn insert_instance_in_write_at(
    write: &redb::WriteTransaction,
    seal_key: &hub_crypto::WebxdcStorageKey,
    record: &WebxdcInstance,
    now_ms: u64,
) -> Result<bool, WebxdcStateError> {
    let key = instance_key(record.account, &record.instance);
    // HUNT-apps-6: an id its place does not derive names nothing; a DM carrying one stays a
    // DM with a plain attachment.
    if !record.is_bound_to_place() {
        return Ok(false);
    }
    if instance_in_write(write, record.account, &record.instance)?.is_some() {
        return Ok(false);
    }
    if is_removed_in_write(write, record.account, &record.instance)? {
        return Ok(false);
    }
    // HUNT-apps-9: the name is host chrome text; it never carries direction overrides.
    let mut record = record.clone();
    record.manifest_name = hub_core::webxdc::display_safe(&record.manifest_name);
    let record = &record;
    let row = encode_instance(record)?;
    write
        .open_table(schema::WEBXDC_INSTANCES)?
        .insert(key.as_slice(), row.as_slice())?;
    instances_changed_in_write(write, record.account)?;
    note_activity_in_write(
        write,
        record.account,
        &record.instance,
        record.created_at_ms,
    )?;
    if let Some(delivery) = record.dm_delivery() {
        write.open_table(schema::WEBXDC_INSTANCE_MESSAGES)?.insert(
            message_key(record.account, delivery).as_slice(),
            record.instance.as_slice(),
        )?;
    }
    // An update that arrived before this DM was receipted and kept; it applies now, in
    // arrival order, before any later update.
    replay_pending_updates(write, seal_key, record, now_ms)?;
    Ok(true)
}

/// Notes that an instance of `account` was added or deleted
/// ([`WebxdcStateRepository::instances_revision`]).
fn instances_changed_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
) -> Result<(), WebxdcStateError> {
    let mut table = write.open_table(schema::WEBXDC_INSTANCES_REVISION)?;
    let held = table
        .get(account.as_bytes().as_slice())?
        .and_then(|value| <[u8; 8]>::try_from(value.value()).ok())
        .map_or(0, u64::from_be_bytes);
    table.insert(
        account.as_bytes().as_slice(),
        held.wrapping_add(1).to_be_bytes().as_slice(),
    )?;
    Ok(())
}

/// Remove the row the instance-message index names, if the message had one.
pub(crate) fn delete_for_message_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    delivery: DeliveryId,
) -> Result<Option<WebxdcInstanceId>, WebxdcStateError> {
    let instance: WebxdcInstanceId = {
        let table = write.open_table(schema::WEBXDC_INSTANCE_MESSAGES)?;
        let Some(value) = table.get(message_key(account, delivery).as_slice())? else {
            return Ok(None);
        };
        value
            .value()
            .try_into()
            .map_err(|_| WebxdcStateError::Corrupt("instance message index is invalid"))?
    };
    delete_instance_in_write(write, account, &instance)?;
    // A removed instance kept only its tombstone and this index: both go with the message.
    write
        .open_table(schema::WEBXDC_REMOVED_INSTANCES)?
        .remove(instance_key(account, &instance).as_slice())?;
    write
        .open_table(schema::WEBXDC_INSTANCE_MESSAGES)?
        .remove(message_key(account, delivery).as_slice())?;
    Ok(Some(instance))
}

/// Whether the owner removed `instance` from its chat (review M2).
fn is_removed_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    instance: &WebxdcInstanceId,
) -> Result<bool, WebxdcStateError> {
    Ok(write
        .open_table(schema::WEBXDC_REMOVED_INSTANCES)?
        .get(instance_key(account, instance).as_slice())?
        .is_some())
}

/// Remove every row one instance owns. Returns whether the instance existed.
pub(crate) fn delete_instance_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    instance: &WebxdcInstanceId,
) -> Result<bool, WebxdcStateError> {
    let key = instance_key(account, instance);
    let Some(record) = instance_in_write(write, account, instance)? else {
        return Ok(false);
    };
    let prefix = update_prefix(account, instance);
    let mut update_keys = Vec::new();
    let mut updates_seen = Vec::new();
    let mut author_keys = Vec::new();
    {
        // The local serial is the key's last eight bytes, so a delete never needs the
        // sealing key to open rows it is about to remove.
        let updates = write.open_table(schema::WEBXDC_UPDATES)?;
        for entry in updates.range::<&[u8]>(prefix.as_slice()..)? {
            let (row_key, _) = entry?;
            let key = row_key.value();
            if !key.starts_with(&prefix) {
                break;
            }
            update_keys.push(key.to_vec());
            if let Some(serial) = key.get(key.len().saturating_sub(8)..)
                && let Ok(serial) = <[u8; 8]>::try_from(serial)
            {
                updates_seen.push(u64::from_be_bytes(serial));
            }
        }
    }
    {
        let authors = write.open_table(schema::WEBXDC_UPDATE_AUTHORS)?;
        for entry in authors.range::<&[u8]>(prefix.as_slice()..)? {
            let (row_key, _) = entry?;
            if !row_key.value().starts_with(&prefix) {
                break;
            }
            author_keys.push(row_key.value().to_vec());
        }
    }
    // Only a DM instance's updates have history rows: a channel's are its lane objects.
    if let Some(peer) = record.dm_peer() {
        for local_serial in updates_seen {
            crate::message_archive::remove_app_update_in_write(
                write,
                account,
                peer,
                *instance,
                local_serial,
            )
            .map_err(|_| {
                WebxdcStateError::Corrupt("mini app update history row could not be removed")
            })?;
        }
    }
    {
        let mut updates = write.open_table(schema::WEBXDC_UPDATES)?;
        for row_key in update_keys {
            updates.remove(row_key.as_slice())?;
        }
    }
    {
        let mut authors = write.open_table(schema::WEBXDC_UPDATE_AUTHORS)?;
        for row_key in author_keys {
            authors.remove(row_key.as_slice())?;
        }
    }
    for table in [
        schema::WEBXDC_UPDATE_CURSORS,
        schema::WEBXDC_UPDATE_USAGE,
        schema::WEBXDC_AUTHOR_PURGES,
    ] {
        let mut table = write.open_table(table)?;
        let mut keys = Vec::new();
        for entry in table.range::<&[u8]>(prefix.as_slice()..)? {
            let (row_key, _) = entry?;
            if !row_key.value().starts_with(&prefix) {
                break;
            }
            keys.push(row_key.value().to_vec());
        }
        for row_key in keys {
            table.remove(row_key.as_slice())?;
        }
    }
    if let Some(peer) = record.dm_peer() {
        let rows = pending_rows_of_instance(write, account, peer, instance)?;
        let mut table = write.open_table(schema::WEBXDC_PENDING_UPDATES)?;
        for (row_key, _) in rows {
            table.remove(row_key.as_slice())?;
        }
    }
    write
        .open_table(schema::WEBXDC_RECENT_AUTHORS)?
        .remove(prefix.as_slice())?;
    {
        let mut pace = write.open_table(schema::WEBXDC_DM_PACE)?;
        let keys = pace
            .range::<&[u8]>(prefix.as_slice()..)?
            .map(|entry| entry.map(|(key, _)| key.value().to_vec()))
            .take_while(|key| key.as_ref().map_or(true, |key| key.starts_with(&prefix)))
            .collect::<Result<Vec<_>, _>>()?;
        for row_key in keys {
            pace.remove(row_key.as_slice())?;
        }
    }
    outgoing::forget_accepted_in_write(write, account, instance)?;
    instances_changed_in_write(write, account)?;
    write
        .open_table(schema::WEBXDC_INSTANCES)?
        .remove(key.as_slice())?;
    write
        .open_table(schema::WEBXDC_HOSTED_INSTANCES)?
        .remove(key.as_slice())?;
    forget_activity_in_write(write, account, instance)?;
    write
        .open_table(schema::WEBXDC_OPENED_AT)?
        .remove(key.as_slice())?;
    if let Some(delivery) = record.dm_delivery() {
        write
            .open_table(schema::WEBXDC_INSTANCE_MESSAGES)?
            .remove(message_key(account, delivery).as_slice())?;
    }
    let instance_hex = data_encoding::HEXLOWER.encode(instance);
    write
        .open_table(schema::WEBXDC_STORAGE)?
        .remove(crate::webxdc_storage::row_key(account, &instance_hex).as_slice())?;
    crate::webxdc_storage::forget_aside_in_write(write, account, &instance_hex)?;
    Ok(true)
}

/// Apply one friend's verified update inside the receipt's own write: the live friend
/// packet and its mailbox copy both land here, judged on the packet's signed time, not on
/// when it arrived (HUNT-apps-1). The author is the packet's verified sender;
/// an update for an instance whose conversation is with another account changes nothing,
/// and an instance not here yet makes the update wait for it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn receive_friend_update_in_write(
    write: &redb::WriteTransaction,
    seal_key: &hub_crypto::WebxdcStorageKey,
    account: AccountId,
    author_account: AccountId,
    author_device: DeviceId,
    update: &hub_core::webxdc::DirectMessageAppUpdate,
    received_at_ms: u64,
    signed_at_ms: u64,
) -> Result<WebxdcUpdateOutcome, WebxdcStateError> {
    if instance_in_write(write, account, &update.instance)?
        .is_some_and(|instance| instance.dm_peer() != Some(author_account))
    {
        return Ok(WebxdcUpdateOutcome::UnknownInstance);
    }
    let outcome = append_update_in_write(
        write,
        seal_key,
        account,
        &update.instance,
        author_account,
        author_device,
        update.serial,
        update.payload.as_slice().to_vec(),
        update.summary.as_str().to_owned(),
        update.seen.as_slice().to_vec(),
        update.checkpoint(),
        received_at_ms,
        Some(signed_at_ms),
    )?;
    // Review 5.2: a judged update may be the predecessor its successors wait for.
    if !matches!(outcome, WebxdcUpdateOutcome::Pending)
        && let Some(record) = instance_in_write(write, account, &update.instance)?
    {
        replay_pending_updates(write, seal_key, &record, received_at_ms)?;
    }
    Ok(outcome)
}

/// [`WebxdcStateRepository::apply_copied_update`] inside `write`.
pub(crate) fn apply_copied_update_in_write(
    write: &redb::WriteTransaction,
    key: &hub_crypto::WebxdcStorageKey,
    account: AccountId,
    entry: &hub_core::dm_history::DmHistoryAppUpdate,
    admitted_at_ms: u64,
) -> Result<WebxdcUpdateOutcome, WebxdcStateError> {
    let update = entry
        .update()
        .map_err(|_| WebxdcStateError::InvalidUpdate)?;
    update
        .validate_shape()
        .map_err(|_| WebxdcStateError::InvalidUpdate)?;
    // The own device this copy comes from judged the author's updates in their order. What it
    // holds no row for between two of them was released by a checkpoint or judged out, and no
    // copy can ever bring it: the copy's own update is the next one due here. One that waits
    // here in between came from the author itself and is judged in its place first.
    let paced = entry.author_account != account
        && instance_in_write(write, account, &update.instance)?
            .is_some_and(|record| record.dm_peer().is_some() && !record.mode.waiting_for_state());
    if paced {
        let pace_key = cursor_key(
            account,
            &update.instance,
            entry.author_account,
            entry.author_device,
        );
        for waiting in take_waiting_before(
            write,
            key,
            account,
            &update.instance,
            entry.author_account,
            entry.author_device,
            update.serial,
            admitted_at_ms,
        )? {
            pace_reaches_in_write(write, &pace_key, waiting.author_serial)?;
            append_pending_in_write(write, key, account, &update.instance, waiting)?;
        }
        pace_reaches_in_write(write, &pace_key, update.serial)?;
    }
    // An update written while its author was blocked is judged out in its place by the append,
    // as at the original receipt: no row, here as there.
    let outcome = append_update_in_write(
        write,
        key,
        account,
        &update.instance,
        entry.author_account,
        entry.author_device,
        update.serial,
        update.payload.as_slice().to_vec(),
        update.summary.as_str().to_owned(),
        update.seen.as_slice().to_vec(),
        update.checkpoint(),
        admitted_at_ms,
        Some(entry.signed_at_ms),
    )?;
    // As at a direct receipt: the copy may be the predecessor its successors wait for.
    if paced && let Some(record) = instance_in_write(write, account, &update.instance)? {
        replay_pending_updates(write, key, &record, admitted_at_ms)?;
    }
    Ok(outcome)
}

/// Makes `serial` the next sequence due of one author device, unless a later one is.
fn pace_reaches_in_write(
    write: &redb::WriteTransaction,
    pace_key: &[u8],
    serial: u64,
) -> Result<(), WebxdcStateError> {
    let (next, times) = dm_pace_in_write(write, pace_key)?;
    if serial > next {
        write_dm_pace_in_write(write, pace_key, serial, &times)?;
    }
    Ok(())
}

/// Takes the updates of one author device that wait in `instance` for a predecessor and come
/// before `serial`, in sequence order; one past its TTL or unreadable is only dropped.
#[allow(clippy::too_many_arguments)]
fn take_waiting_before(
    write: &redb::WriteTransaction,
    seal_key: &hub_crypto::WebxdcStorageKey,
    account: AccountId,
    instance: &WebxdcInstanceId,
    author_account: AccountId,
    author_device: DeviceId,
    serial: u64,
    now_ms: u64,
) -> Result<Vec<WebxdcPendingUpdate>, WebxdcStateError> {
    let mut prefix = pending_instance_prefix(account, author_account, instance);
    prefix.extend_from_slice(author_device.as_bytes());
    let mut end = prefix.clone();
    end.extend_from_slice(&serial.to_be_bytes());
    let mut table = write.open_table(schema::WEBXDC_PENDING_UPDATES)?;
    let mut rows = Vec::new();
    for entry in table.range::<&[u8]>(prefix.as_slice()..end.as_slice())? {
        let (key, value) = entry?;
        rows.push((key.value().to_vec(), value.value().to_vec()));
    }
    let mut waiting = Vec::with_capacity(rows.len());
    for (key, value) in rows {
        table.remove(key.as_slice())?;
        if let Ok(update) = decode_pending(&value, seal_key, account, instance)
            && now_ms.saturating_sub(update.received_at_ms) <= WEBXDC_PENDING_UPDATE_TTL_MS
        {
            waiting.push(update);
        }
    }
    Ok(waiting)
}

/// Judges one update that waited, as at its own receipt.
fn append_pending_in_write(
    write: &redb::WriteTransaction,
    seal_key: &hub_crypto::WebxdcStorageKey,
    account: AccountId,
    instance: &WebxdcInstanceId,
    update: WebxdcPendingUpdate,
) -> Result<WebxdcUpdateOutcome, WebxdcStateError> {
    append_update_in_write(
        write,
        seal_key,
        account,
        instance,
        update.author_account,
        update.author_device,
        update.author_serial,
        update.payload,
        update.summary,
        update.seen,
        update.checkpoint,
        update.received_at_ms,
        Some(update.signed_at_ms),
    )
}

/// Accept one verified update inside `write`. See [`WebxdcStateRepository::append_update`].
#[allow(clippy::too_many_arguments)]
pub(crate) fn append_update_in_write(
    write: &redb::WriteTransaction,
    seal_key: &hub_crypto::WebxdcStorageKey,
    account: AccountId,
    instance: &WebxdcInstanceId,
    author_account: AccountId,
    author_device: DeviceId,
    author_serial: u64,
    payload: Vec<u8>,
    summary: String,
    seen: Vec<WebxdcSeen>,
    checkpoint: u64,
    received_at_ms: u64,
    signed_at_ms: Option<u64>,
) -> Result<WebxdcUpdateOutcome, WebxdcStateError> {
    if author_serial == 0
        || checkpoint > author_serial
        || all_zero(author_account.as_bytes())
        || all_zero(author_device.as_bytes())
        || payload.len() > WEBXDC_MAX_UPDATE_BYTES
        || summary.len() > WEBXDC_MAX_SUMMARY_BYTES
        || seen.len() > WEBXDC_MAX_SEEN
    {
        return Err(WebxdcStateError::InvalidUpdate);
    }
    let key = instance_key(account, instance);
    let Some(mut record) = instance_in_write(write, account, instance)? else {
        // A removed app takes no update and keeps none waiting.
        if is_removed_in_write(write, account, instance)? {
            return Ok(WebxdcUpdateOutcome::UnknownInstance);
        }
        if serde_json::from_slice::<serde_json::Value>(&payload).is_err() {
            return Ok(WebxdcUpdateOutcome::InvalidPayload);
        }
        return buffer_pending_update(
            write,
            seal_key,
            account,
            instance,
            WebxdcPendingUpdate {
                author_account,
                author_device,
                author_serial,
                payload,
                summary,
                seen,
                received_at_ms,
                signed_at_ms: signed_at_ms.unwrap_or(received_at_ms),
                checkpoint,
            },
        );
    };
    if !record.admits_author(author_account) {
        return Err(WebxdcStateError::AuthorNotInConversation);
    }
    // Compaction: nothing is stored before the carried state, which is the instance's first
    // row; an update that comes first waits for it like one whose instance is not here.
    if record.mode.waiting_for_state() {
        return buffer_pending_update(
            write,
            seal_key,
            account,
            instance,
            WebxdcPendingUpdate {
                author_account,
                author_device,
                author_serial,
                payload,
                summary,
                seen,
                received_at_ms,
                signed_at_ms: signed_at_ms.unwrap_or(received_at_ms),
                checkpoint,
            },
        );
    }
    // The app update contract carries the page's JSON text. A body that is not
    // JSON is dropped here, before any row exists, and counted: the receipt
    // stays with the packet, and no later open or delivery pass can wedge on it.
    // HUNT-apps-1/2, review 5.2: a friend's DM update keeps its author device's pace -- the
    // sliding window of contract 4.5 on its signed time (never past this device's clock and
    // the allowed skew, nor before the instance's creation) -- judged in sequence order, so
    // devices whose clocks agree within the skew keep the same set in any arrival order; an
    // update signed past a device's own clock is judged at that device's clamp, so devices
    // whose clocks differ more may keep different sets of such updates. An update whose
    // predecessor is not here yet waits for it; one judged before is never judged again. The author's host refuses a write past it before sending.
    let mut dm_pace = None;
    if let Some(signed_at_ms) = signed_at_ms
        && author_account != record.account
        && record.dm_peer().is_some()
    {
        let pace_key = cursor_key(account, instance, author_account, author_device);
        let (next, times) = dm_pace_in_write(write, &pace_key)?;
        if author_serial > next {
            return buffer_pending_update(
                write,
                seal_key,
                account,
                instance,
                WebxdcPendingUpdate {
                    author_account,
                    author_device,
                    author_serial,
                    payload,
                    summary,
                    seen,
                    received_at_ms,
                    signed_at_ms,
                    checkpoint,
                },
            );
        }
        if author_serial == next {
            let written_while_blocked = crate::account_blocks::sent_while_blocked_in_write(
                write,
                account,
                author_account,
                signed_at_ms,
            )?;
            // CLK-A10: nor before the instance was created, a time every device reads from the
            // same signed create, so a run signed as made in 1970 buys no pace.
            let signed_at_ms = signed_at_ms
                .max(record.created_at_ms)
                .min(received_at_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS));
            let step = DmPaceStep {
                key: pace_key,
                next,
                paced: hub_core::webxdc_records::APP_UPDATE_PACE.paced(signed_at_ms, &times),
                times,
                signed_at_ms,
            };
            // What the author wrote while this account blocked it is never applied, not even
            // after the unblock. It is still judged in its place, so the author's later updates
            // are not left waiting for it.
            if written_while_blocked {
                step.judged(write, false)?;
                return Ok(WebxdcUpdateOutcome::WrittenWhileBlocked);
            }
            dm_pace = Some(step);
        } else if write
            .open_table(schema::WEBXDC_UPDATE_AUTHORS)?
            .get(
                author_key(
                    account,
                    instance,
                    author_account,
                    author_device,
                    author_serial,
                )
                .as_slice(),
            )?
            .is_none()
        {
            // Judged before and kept out: it stays out.
            return Ok(WebxdcUpdateOutcome::TooFast);
        }
    }
    if serde_json::from_slice::<serde_json::Value>(&payload).is_err() {
        if let Some(step) = &dm_pace {
            step.judged(write, false)?;
        }
        record.dropped_updates = record.dropped_updates.saturating_add(1);
        write
            .open_table(schema::WEBXDC_INSTANCES)?
            .insert(key.as_slice(), encode_instance(&record)?.as_slice())?;
        return Ok(WebxdcUpdateOutcome::InvalidPayload);
    }
    if let Some(step) = dm_pace.as_ref().filter(|step| step.paced) {
        step.judged(write, false)?;
        record.dropped_updates = record.dropped_updates.saturating_add(1);
        write
            .open_table(schema::WEBXDC_INSTANCES)?
            .insert(key.as_slice(), encode_instance(&record)?.as_slice())?;
        return Ok(WebxdcUpdateOutcome::TooFast);
    }
    // YI-2 moderation: an update its author signed within the window of one of the author's
    // purges here stays out, even after the purge cleared the author's share.
    let effective_signed_at = signed_at_ms.unwrap_or(received_at_ms);
    if author_purged_in_write(
        write,
        account,
        instance,
        author_account,
        effective_signed_at,
    )? {
        if let Some(step) = &dm_pace {
            step.judged(write, false)?;
        }
        return Ok(WebxdcUpdateOutcome::Purged);
    }
    // YI-2: charged on the body as signed, before the summary is made display safe.
    let charge = update_charge(&payload, &summary, &seen);
    // HUNT-apps-9: the summary is host chrome text; it never carries direction overrides.
    let summary = hub_core::webxdc::display_safe(&summary);
    // Review 5.9: `seen` is the author's signed claim and is stored exactly as signed, so
    // every device holds the same claim for the same update whatever arrived first. Its shape
    // was checked when the body decoded; an entry naming no one is refused here too.
    if seen.iter().enumerate().any(|(index, entry)| {
        entry.serial == 0
            || all_zero(entry.account.as_bytes())
            || all_zero(entry.device.as_bytes())
            || seen[..index]
                .iter()
                .any(|earlier| earlier.account == entry.account && earlier.device == entry.device)
    }) {
        return Err(WebxdcStateError::InvalidUpdate);
    }
    let update = WebxdcUpdate {
        local_serial: record.next_serial,
        author_account,
        author_device,
        author_serial,
        payload,
        summary,
        seen,
        received_at_ms,
        carry: false,
        signed_at_ms: signed_at_ms.unwrap_or(received_at_ms),
        checkpoint,
    };
    let row = encode_update(&update, seal_key, account, instance)?;
    let dedupe_key = author_key(
        account,
        instance,
        author_account,
        author_device,
        author_serial,
    );
    {
        let authors = write.open_table(schema::WEBXDC_UPDATE_AUTHORS)?;
        if let Some(existing) = authors.get(dedupe_key.as_slice())? {
            let (existing_serial, _) = decode_author_entry(existing.value())?;
            let updates = write.open_table(schema::WEBXDC_UPDATES)?;
            let existing_row = updates
                .get(update_key(account, instance, existing_serial).as_slice())?
                .map(|value| decode_update(value.value(), seal_key, account, instance));
            return Ok(match existing_row {
                Some(Ok(existing))
                    if existing.payload == update.payload
                        && existing.summary == update.summary
                        && existing.seen == update.seen
                        && existing.checkpoint == update.checkpoint =>
                {
                    WebxdcUpdateOutcome::Duplicate
                }
                Some(Ok(_)) => WebxdcUpdateOutcome::Conflict,
                // HUNT-apps-3: the held row no longer opens, or was quarantined: the sequence
                // is held, so the re-delivery is judged as the duplicate it is and its receipt
                // goes through.
                Some(Err(_)) | None => WebxdcUpdateOutcome::Duplicate,
            });
        }
    }
    let local_serial = record.next_serial;
    // YI-2: each author device is judged on its own share of live state, never on what others
    // wrote, and the log is never cut at its head (see `admit_to_share_in_write`).
    match admit_to_share_in_write(
        write,
        &mut record,
        author_account,
        author_device,
        author_serial,
        charge,
        checkpoint,
    )? {
        ShareVerdict::Admitted => {}
        ShareVerdict::Released => {
            if let Some(step) = &dm_pace {
                step.judged(write, false)?;
            }
            return Ok(WebxdcUpdateOutcome::Released);
        }
        ShareVerdict::Full => {
            if let Some(step) = &dm_pace {
                step.judged(write, false)?;
            }
            record.dropped_updates = record.dropped_updates.saturating_add(1);
            write
                .open_table(schema::WEBXDC_INSTANCES)?
                .insert(key.as_slice(), encode_instance(&record)?.as_slice())?;
            return Ok(WebxdcUpdateOutcome::Full);
        }
    }
    write.open_table(schema::WEBXDC_UPDATES)?.insert(
        update_key(account, instance, local_serial).as_slice(),
        row.as_slice(),
    )?;
    write.open_table(schema::WEBXDC_UPDATE_AUTHORS)?.insert(
        dedupe_key.as_slice(),
        encode_author_entry(local_serial, charge).as_slice(),
    )?;
    let cursor = cursor_key(account, instance, author_account, author_device);
    {
        let mut cursors = write.open_table(schema::WEBXDC_UPDATE_CURSORS)?;
        let held = cursors
            .get(cursor.as_slice())?
            .map(|value| {
                value
                    .value()
                    .try_into()
                    .map(u64::from_be_bytes)
                    .map_err(|_| WebxdcStateError::Corrupt("update cursor sequence"))
            })
            .transpose()?
            .unwrap_or(0);
        if author_serial > held {
            cursors.insert(cursor.as_slice(), author_serial.to_be_bytes().as_slice())?;
        }
    }
    note_recent_author_in_write(
        write,
        account,
        instance,
        WebxdcSeen {
            account: author_account,
            device: author_device,
            serial: author_serial,
        },
    )?;
    record.next_serial = local_serial
        .checked_add(1)
        .ok_or(WebxdcStateError::Corrupt("update sequence exhausted"))?;
    write
        .open_table(schema::WEBXDC_INSTANCES)?
        .insert(key.as_slice(), encode_instance(&record)?.as_slice())?;
    note_activity_in_write(write, account, instance, received_at_ms)?;
    if let Some(step) = &dm_pace {
        step.judged(write, true)?;
    }
    // Yapps lane 2 (review 5.6): every stored DM update, whichever side wrote it and however
    // it came (authored, received, replayed from waiting, copied from a sibling or a share),
    // gets its DM history row in this same write, so any device of the account serves both
    // sides to a later one.
    if let Some(peer) = record.dm_peer() {
        crate::message_archive::append_app_update_log_in_write(
            write,
            account,
            peer,
            *instance,
            local_serial,
        )
        .map_err(|_| WebxdcStateError::Corrupt("the update's history row could not be written"))?;
    }
    Ok(WebxdcUpdateOutcome::Inserted {
        serial: local_serial,
    })
}

/// One friend update judged in sequence order (see [`append_update_in_write`]).
struct DmPaceStep {
    key: Vec<u8>,
    next: u64,
    paced: bool,
    times: Vec<u64>,
    signed_at_ms: u64,
}

impl DmPaceStep {
    /// Records that the update of sequence `next` is judged: the next one is due, and an
    /// `effective` one joins the window.
    fn judged(
        &self,
        write: &redb::WriteTransaction,
        effective: bool,
    ) -> Result<(), WebxdcStateError> {
        let mut times = self.times.clone();
        if effective {
            times.insert(0, self.signed_at_ms);
            times.truncate(hub_core::webxdc_records::APP_UPDATE_PACE.burst);
        }
        write_dm_pace_in_write(write, &self.key, self.next.saturating_add(1), &times)
    }
}

/// One author device's DM pace: the next sequence due and the signed times of its newest
/// effective updates, newest first (at most a burst). A device never judged starts at 1.
fn dm_pace_in_write(
    write: &redb::WriteTransaction,
    key: &[u8],
) -> Result<(u64, Vec<u64>), WebxdcStateError> {
    let table = write.open_table(schema::WEBXDC_DM_PACE)?;
    let Some(value) = table.get(key)? else {
        return Ok((1, Vec::new()));
    };
    let bytes = value.value();
    if bytes.len() < 8 || bytes.len() % 8 != 0 {
        return Err(WebxdcStateError::Corrupt("dm pace row is invalid"));
    }
    let mut words = bytes
        .chunks_exact(8)
        .map(|chunk| u64::from_be_bytes(chunk.try_into().unwrap_or([0; 8])));
    let next = words.next().unwrap_or(1);
    Ok((next, words.collect()))
}

fn write_dm_pace_in_write(
    write: &redb::WriteTransaction,
    key: &[u8],
    next: u64,
    times: &[u64],
) -> Result<(), WebxdcStateError> {
    let mut value = Vec::with_capacity(8 * (1 + times.len()));
    value.extend_from_slice(&next.to_be_bytes());
    for time in times {
        value.extend_from_slice(&time.to_be_bytes());
    }
    write
        .open_table(schema::WEBXDC_DM_PACE)?
        .insert(key, value.as_slice())?;
    Ok(())
}

/// The latest signed time the author's pace counts: this device's clock plus the allowed skew,
/// the bound the receiver's judgement uses for a signed time past its own clock. A raw future
/// time kept in the window would hold the author back for as long as it lies ahead.
fn author_pace_ceiling(now_ms: u64) -> u64 {
    now_ms.saturating_add(ALLOWED_CLOCK_SKEW_MS)
}

/// When the next update signed at `at_ms` would have effect again, given the window's signed
/// times `times` (newest first), judged as a receiver would: no time counts past `now_ms` plus
/// the allowed skew, on read or write.
fn author_paced_until(times: &[u64], at_ms: u64, now_ms: u64) -> Option<u64> {
    let ceiling = author_pace_ceiling(now_ms);
    let clamped: Vec<u64> = times.iter().map(|time| (*time).min(ceiling)).collect();
    let pace = hub_core::webxdc_records::APP_UPDATE_PACE;
    pace.free_at(&clamped)
        .filter(|_| pace.paced(at_ms.min(ceiling), &clamped))
}

/// The author's side of the DM pace: when this device's next update of `instance`, signed at
/// `at_ms`, would have effect on its friend's devices again, if it would have none now.
pub(crate) fn dm_author_paced_until_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    instance: &WebxdcInstanceId,
    device: DeviceId,
    at_ms: u64,
) -> Result<Option<u64>, WebxdcStateError> {
    let (_, times) = dm_pace_in_write(write, &cursor_key(account, instance, account, device))?;
    Ok(author_paced_until(
        &times,
        at_ms,
        hub_core::time::unix_now_ms_saturating(),
    ))
}

/// Notes this device's own authored update, signed at `at_ms`, in its pace window.
pub(crate) fn note_dm_author_update_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    instance: &WebxdcInstanceId,
    device: DeviceId,
    at_ms: u64,
) -> Result<(), WebxdcStateError> {
    let key = cursor_key(account, instance, account, device);
    let (next, mut times) = dm_pace_in_write(write, &key)?;
    let ceiling = author_pace_ceiling(hub_core::time::unix_now_ms_saturating());
    times.insert(0, at_ms.min(ceiling));
    times.truncate(hub_core::webxdc_records::APP_UPDATE_PACE.burst);
    write_dm_pace_in_write(write, &key, next, &times)
}

/// Advance one instance's `last_seen_serial`.
pub(crate) fn mark_seen_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    instance: &WebxdcInstanceId,
    serial: u64,
) -> Result<(), WebxdcStateError> {
    let key = instance_key(account, instance);
    let Some(mut record) = instance_in_write(write, account, instance)? else {
        return Ok(());
    };
    if serial > record.last_seen_serial {
        record.last_seen_serial = serial;
        write
            .open_table(schema::WEBXDC_INSTANCES)?
            .insert(key.as_slice(), encode_instance(&record)?.as_slice())?;
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum WebxdcStateError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("mini app instance row is corrupt: {0}")]
    Corrupt(&'static str),
    #[error("mini app update is invalid")]
    InvalidUpdate,
    #[error("mini app update author is not in the conversation")]
    AuthorNotInConversation,
    #[error("mini app instance is unknown")]
    UnknownInstance,
    #[error("mini app update limit request is invalid")]
    InvalidLimit,
    /// Review 5.8: an app room's instance is never removed from one device.
    #[error("an app room's mini app cannot be removed from this device")]
    AppRoomNotRemovable,
    /// HUNT-apps-1: the update's instance is not here and the sender's waiting room is full:
    /// refused before its receipt, so the sender offers it again later.
    #[error("mini app update waits for its instance and the waiting room is full")]
    WaitingFull,
}

/// One lane update a sync pass applies ([`WebxdcStateRepository::apply_lane_updates`]): the
/// lane's signed author and time and the decrypted body.
#[derive(Clone, Debug)]
pub struct WebxdcLaneUpdate {
    pub author_account: AccountId,
    pub author_device: DeviceId,
    pub update: hub_core::webxdc::DirectMessageAppUpdate,
    pub signed_at_ms: u64,
}

/// How full one of this account's own devices' share of an instance is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebxdcShareState {
    Open,
    /// At least [`hub_core::webxdc::WEBXDC_UPDATE_SHARE_WARN_BYTES`] in use: the host warns
    /// that the Yapp is nearly full on this device, while every update still saves.
    NearlyFull,
    /// The largest update no longer fits: only a checkpoint saves.
    Full,
}

impl WebxdcShareState {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::NearlyFull => "nearly_full",
            Self::Full => "full",
        }
    }
}

/// One of this account's own devices' share of an instance ([`WebxdcStateRepository::own_share`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WebxdcOwnShare {
    /// The newest checkpoint the device wrote, 0 for none: what its next update names, unless
    /// that update is a checkpoint itself.
    pub checkpoint: u64,
    charged: u64,
    past_edge: bool,
}

impl WebxdcOwnShare {
    /// Whether an update of `payload_bytes` is admitted on every device. A checkpoint always
    /// is: it releases every earlier row of the device. Otherwise the largest summary and
    /// causal set the payload can come with are charged, so a write let through is never
    /// refused at admission.
    #[must_use]
    pub fn admits(&self, payload_bytes: usize, checkpoint: bool) -> bool {
        if checkpoint {
            return true;
        }
        // A new update of this device takes a sequence above every one it signed, so once an
        // edge is known it falls past the share.
        !self.past_edge
            && self.charged.saturating_add(largest_charge(payload_bytes))
                <= WEBXDC_UPDATE_BYTES_PER_AUTHOR_DEVICE
    }

    /// What a host tells its person: full once the largest update no longer fits.
    #[must_use]
    pub fn state(&self) -> WebxdcShareState {
        if !self.admits(WEBXDC_MAX_UPDATE_BYTES, false) {
            WebxdcShareState::Full
        } else if self.charged >= hub_core::webxdc::WEBXDC_UPDATE_SHARE_WARN_BYTES {
            WebxdcShareState::NearlyFull
        } else {
            WebxdcShareState::Open
        }
    }
}

/// The most an update with a payload of `payload_bytes` can charge.
fn largest_charge(payload_bytes: usize) -> u64 {
    (payload_bytes as u64)
        .saturating_add(WEBXDC_MAX_SUMMARY_BYTES as u64)
        .saturating_add((WEBXDC_MAX_SEEN as u64).saturating_mul(SEEN_ENTRY_CHARGE))
        .saturating_add(UPDATE_BASE_CHARGE)
}

store_error_from_redb!(WebxdcStateError);

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::ids::ContentId;

    const ACCOUNT: AccountId = AccountId::from_bytes([7; 32]);
    const PEER: AccountId = AccountId::from_bytes([8; 32]);
    const DEVICE: DeviceId = DeviceId::from_bytes([9; 32]);
    const OTHER_DEVICE: DeviceId = DeviceId::from_bytes([10; 32]);
    const SALT: WebxdcSalt = [0x16; 32];
    /// The DM instance `PEER` started with `ACCOUNT`: bound to the conversation (HUNT-apps-6).
    static INSTANCE: std::sync::LazyLock<WebxdcInstanceId> =
        std::sync::LazyLock::new(|| hub_core::webxdc::dm_instance_id(PEER, ACCOUNT, &SALT));
    const DELIVERY: DeliveryId = DeliveryId::from_bytes([0x12; 16]);

    fn bundle() -> WebxdcBundleRef {
        WebxdcBundleRef {
            content_id: ContentId::from_bytes([0x13; 32]),
            ciphertext_blob_hash: CiphertextBlobHash::from_bytes([0x14; 32]),
            ciphertext_bytes: 2,
            plaintext_bytes: 1,
            file_name: "app.xdc".to_owned(),
            media_type: "application/x-webxdc".to_owned(),
        }
    }

    fn record() -> WebxdcInstance {
        WebxdcInstance {
            account: ACCOUNT,
            instance: *INSTANCE,
            created_by: PEER,
            place: WebxdcPlace::Dm {
                peer: PEER,
                message_delivery_id: DELIVERY,
            },
            salt: SALT,
            manifest_name: "Shared list".to_owned(),
            icon_hash: None,
            bundle_hash: [0x12; 32],
            bundle: bundle(),
            next_sequence: 1,
            next_serial: 1,
            dropped_updates: 0,
            last_seen_serial: 0,
            created_at_ms: 1,
            mode: Default::default(),
        }
    }

    /// Two sends of one `.xdc` encrypt differently but name the same app hash; a changed bundle
    /// names another. The row keeps the hash across its encode and decode.
    #[test]
    fn two_sends_of_one_bundle_share_the_bundle_hash_and_a_changed_bundle_does_not() {
        let first = record();
        let mut second = record();
        second.salt = [0x23; 32];
        second.instance = hub_core::webxdc::dm_instance_id(PEER, ACCOUNT, &second.salt);
        second.bundle = WebxdcBundleRef {
            content_id: ContentId::from_bytes([0x24; 32]),
            ciphertext_blob_hash: CiphertextBlobHash::from_bytes([0x25; 32]),
            ciphertext_bytes: 99,
            ..bundle()
        };
        assert_ne!(
            first.bundle.ciphertext_blob_hash,
            second.bundle.ciphertext_blob_hash
        );
        assert_eq!(first.bundle_hash, second.bundle_hash);
        let decoded = decode_instance(&encode_instance(&second).unwrap()).unwrap();
        assert_eq!(decoded.bundle_hash, first.bundle_hash);
        let mut changed = second;
        changed.bundle_hash = [0x26; 32];
        assert_ne!(first.bundle_hash, changed.bundle_hash);
    }

    /// One device for the whole module, so every row a test writes opens again.
    fn test_device() -> &'static hub_crypto::DeviceKeyBundle {
        static DEVICE: std::sync::OnceLock<hub_crypto::DeviceKeyBundle> =
            std::sync::OnceLock::new();
        DEVICE.get_or_init(|| {
            hub_crypto::DeviceKeyBundle::generate(1, &mut hub_crypto::OsEntropy).unwrap()
        })
    }

    fn test_key() -> &'static hub_crypto::WebxdcStorageKey {
        static KEY: std::sync::OnceLock<hub_crypto::WebxdcStorageKey> = std::sync::OnceLock::new();
        KEY.get_or_init(|| hub_crypto::WebxdcStorageKey::for_device(test_device()))
    }

    /// A DM instance number `n` with `PEER`, created at `created_at_ms`.
    fn numbered(n: u32, created_at_ms: u64) -> WebxdcInstance {
        let mut row = record();
        // Never all zero: an all-zero salt or delivery id is no real id and does not read back.
        let mut salt = [0x31_u8; 32];
        salt[..4].copy_from_slice(&n.to_be_bytes());
        row.salt = salt;
        row.instance = hub_core::webxdc::dm_instance_id(PEER, ACCOUNT, &salt);
        let mut delivery = [0x32_u8; 16];
        delivery[..4].copy_from_slice(&n.to_be_bytes());
        row.place = WebxdcPlace::Dm {
            peer: PEER,
            message_delivery_id: DeliveryId::from_bytes(delivery),
        };
        row.manifest_name = format!("App {n}");
        row.created_at_ms = created_at_ms;
        row
    }

    fn send_update(store: &Store, instance: &WebxdcInstanceId, serial: u64, at_ms: u64) {
        store
            .webxdc_state()
            .append_update(
                test_key(),
                ACCOUNT,
                instance,
                PEER,
                DEVICE,
                serial,
                br#"{"move":1}"#.to_vec(),
                String::new(),
                Vec::new(),
                at_ms,
                Some(at_ms),
            )
            .unwrap();
    }

    /// "My Yapps": the newest activity comes first, an update moves its instance up, pages chain
    /// by the cursor without repeats, and a row the filter refuses is skipped (a left chat).
    #[test]
    fn recent_instances_are_ordered_by_activity_paged_and_filtered() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let state = store.webxdc_state();
        for n in 0..5_u32 {
            assert!(
                state
                    .insert_instance(test_key(), &numbered(n, 1_000 + u64::from(n)))
                    .unwrap()
            );
        }
        let ids: Vec<_> = (0..5).map(|n| numbered(n, 0).instance).collect();
        // Creation order, newest first.
        let page = state
            .recent_instances(ACCOUNT, None, 10, 100, &mut |_| true)
            .unwrap();
        let order: Vec<_> = page.rows.iter().map(|row| row.record.instance).collect();
        assert_eq!(order, vec![ids[4], ids[3], ids[2], ids[1], ids[0]]);
        assert_eq!(page.next, None);
        // An update at 9_000 puts the oldest instance first, with that time.
        send_update(&store, &ids[0], 1, 9_000);
        let page = state
            .recent_instances(ACCOUNT, None, 2, 100, &mut |_| true)
            .unwrap();
        assert_eq!(page.rows[0].record.instance, ids[0]);
        assert_eq!(page.rows[0].last_activity_ms, 9_000);
        assert_eq!(page.rows[1].record.instance, ids[4]);
        // An older update never moves an instance back.
        send_update(&store, &ids[0], 2, 5);
        let first = state
            .recent_instances(ACCOUNT, None, 2, 100, &mut |_| true)
            .unwrap();
        assert_eq!(first.rows[0].last_activity_ms, 9_000);
        // Pages chain by the cursor, each instance once.
        let mut seen = Vec::new();
        let mut cursor = None;
        loop {
            let page = state
                .recent_instances(ACCOUNT, cursor.as_ref(), 2, 100, &mut |_| true)
                .unwrap();
            seen.extend(page.rows.iter().map(|row| row.record.instance));
            match page.next {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
        assert_eq!(seen, vec![ids[0], ids[4], ids[3], ids[2], ids[1]]);
        // A refused chat is skipped and does not shorten the page.
        let page = state
            .recent_instances(ACCOUNT, None, 2, 100, &mut |record| {
                record.instance != ids[4]
            })
            .unwrap();
        assert_eq!(
            page.rows
                .iter()
                .map(|row| row.record.instance)
                .collect::<Vec<_>>(),
            vec![ids[0], ids[3]]
        );
        // Another account sees none of it.
        assert!(
            state
                .recent_instances(PEER, None, 10, 100, &mut |_| true)
                .unwrap()
                .rows
                .is_empty()
        );
        // A removed instance leaves the index with its rows.
        assert!(state.remove_instance(ACCOUNT, &ids[0]).unwrap());
        let page = state
            .recent_instances(ACCOUNT, None, 10, 100, &mut |_| true)
            .unwrap();
        assert_eq!(page.rows.len(), 4);
        assert!(page.rows.iter().all(|row| row.record.instance != ids[0]));
        assert!(state.forget_instance(ACCOUNT, &ids[4]).unwrap());
        assert_eq!(
            state
                .recent_instances(ACCOUNT, None, 10, 100, &mut |_| true)
                .unwrap()
                .rows
                .len(),
            3
        );
    }

    /// Cost: with many instances a page reads its own rows and no more, however many follow; and
    /// refused rows are bounded by the scan budget, with a cursor to go on.
    #[test]
    fn recent_instances_read_one_page_and_never_the_whole_account() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let state = store.webxdc_state();
        for n in 0..400_u32 {
            assert!(
                state
                    .insert_instance(test_key(), &numbered(n, 1_000 + u64::from(n)))
                    .unwrap()
            );
        }
        let mut decoded_for = 0_usize;
        let page = state
            .recent_instances(ACCOUNT, None, 30, 90, &mut |_| {
                decoded_for += 1;
                true
            })
            .unwrap();
        assert_eq!(page.rows.len(), 30);
        assert_eq!(page.scanned, 30, "one index row and one instance row each");
        assert_eq!(
            decoded_for, 30,
            "no instance row beyond the page was decoded"
        );
        assert!(page.next.is_some());
        assert_eq!(page.rows[0].record.manifest_name, "App 399");
        // Everything refused: the call stops at the budget, not at the end of the account.
        let mut asked = 0_usize;
        let page = state
            .recent_instances(ACCOUNT, None, 30, 90, &mut |_| {
                asked += 1;
                false
            })
            .unwrap();
        assert!(page.rows.is_empty());
        assert_eq!(page.scanned, 90);
        assert_eq!(asked, 90);
        let cursor = page.next.expect("more follow");
        let next = state
            .recent_instances(ACCOUNT, Some(&cursor), 30, 90, &mut |_| true)
            .unwrap();
        assert_eq!(next.rows[0].record.manifest_name, "App 309");
    }

    /// ADR 0069: only the device whose send path marked an instance hosts it; the mark goes
    /// with the instance.
    #[test]
    fn the_hosted_mark_is_this_devices_own_and_goes_with_the_instance() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let state = store.webxdc_state();
        let row = record();
        assert!(state.insert_instance(test_key(), &row).unwrap());
        assert!(!state.is_hosted(ACCOUNT, &row.instance).unwrap());
        state.mark_hosted(ACCOUNT, &row.instance).unwrap();
        assert!(state.is_hosted(ACCOUNT, &row.instance).unwrap());
        assert!(!state.is_hosted(PEER, &row.instance).unwrap());
        assert!(state.remove_instance(ACCOUNT, &row.instance).unwrap());
        assert!(!state.is_hosted(ACCOUNT, &row.instance).unwrap());
    }

    /// Webxdc S5: a channel instance applies a lane update once, takes author sequences above
    /// what this device already wrote there, and forgetting it drops it.
    #[test]
    fn a_channel_instance_applies_a_lane_update_once_and_never_reissues_a_sequence() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let (room_id, channel_id) = (
            RoomId::from_bytes([0x21; 32]),
            RoomChannelId::from_bytes([0x22; 32]),
        );
        let mut channel = record();
        channel.instance = hub_core::webxdc::channel_instance_id(room_id, channel_id, PEER, &SALT);
        channel.place = WebxdcPlace::Channel {
            room_id,
            channel_id,
            create_operation_id: RoomOperationId::from_bytes([0x23; 32]),
            bundle_origin: RoomOperationId::from_bytes([0x24; 32]),
        };
        let instance = channel.instance;
        let state = store.webxdc_state();
        assert!(state.insert_instance(test_key(), &channel).unwrap());
        let lane = WebxdcLaneUpdate {
            author_account: ACCOUNT,
            author_device: DEVICE,
            update: lane_update(instance, 5),
            signed_at_ms: 1_000,
        };
        // Cost item: a pass applies all its updates in one write; the second copy of the
        // same update in that write is a duplicate.
        assert!(matches!(
            state
                .apply_lane_updates(test_key(), ACCOUNT, &instance, &[lane.clone(), lane])
                .unwrap()
                .as_slice(),
            [
                WebxdcUpdateOutcome::Inserted { .. },
                WebxdcUpdateOutcome::Duplicate
            ]
        ));
        // The row starts at 1, but the device already wrote sequence 5 here.
        assert_eq!(
            state
                .take_lane_sequence(ACCOUNT, &instance, DEVICE, None)
                .unwrap(),
            6
        );
        assert_eq!(
            state
                .take_lane_sequence(ACCOUNT, &instance, DEVICE, None)
                .unwrap(),
            7
        );
        assert!(state.forget_instance(ACCOUNT, &instance).unwrap());
        assert!(state.instance(ACCOUNT, &instance).unwrap().is_none());
    }

    fn lane_update(
        instance: WebxdcInstanceId,
        serial: u64,
    ) -> hub_core::webxdc::DirectMessageAppUpdate {
        lane_update_with(instance, serial, b"{}")
    }

    fn lane_update_with(
        instance: WebxdcInstanceId,
        serial: u64,
        payload: &[u8],
    ) -> hub_core::webxdc::DirectMessageAppUpdate {
        let body = hub_core::webxdc::DirectMessageAppUpdate::encode(
            instance,
            serial,
            payload,
            "",
            Vec::new(),
            0,
        )
        .unwrap();
        hub_core::codec::decode_canonical_body(&body).unwrap()
    }

    /// The author sequences `PEER`'s `DEVICE` holds in `instance`, ascending, and its ledger row.
    fn peer_share(store: &Store, instance: &WebxdcInstanceId) -> (Vec<u64>, AuthorShare) {
        let share_key = cursor_key(ACCOUNT, instance, PEER, DEVICE);
        let read = store.database().begin_read().unwrap();
        let authors = read.open_table(schema::WEBXDC_UPDATE_AUTHORS).unwrap();
        let mut held = Vec::new();
        for entry in authors.range::<&[u8]>(share_key.as_slice()..).unwrap() {
            let (row_key, _) = entry.unwrap();
            let row_key = row_key.value();
            if !row_key.starts_with(&share_key) {
                break;
            }
            let mut sequence = [0_u8; 8];
            sequence.copy_from_slice(&row_key[share_key.len()..]);
            held.push(u64::from_be_bytes(sequence));
        }
        let usage = read.open_table(schema::WEBXDC_UPDATE_USAGE).unwrap();
        let share =
            AuthorShare::decode(usage.get(share_key.as_slice()).unwrap().unwrap().value()).unwrap();
        (held, share)
    }

    /// Hostile review of YI-2: an author device's updates delivered in descending sequence
    /// order (a hostile author signs high sequences with old times, and the app queue applies
    /// the oldest signed first) keep the same rows and ledger as ascending order, and each one
    /// that arrives below a full share reads at most two author index entries, one of them
    /// evicted. The old path read and sorted every held entry for each such arrival.
    #[test]
    fn descending_delivery_past_the_share_stays_linear_and_keeps_the_ascending_rows() {
        let (room_id, channel_id) = (
            RoomId::from_bytes([0x21; 32]),
            RoomChannelId::from_bytes([0x22; 32]),
        );
        let mut channel = record();
        channel.instance = hub_core::webxdc::channel_instance_id(room_id, channel_id, PEER, &SALT);
        channel.place = WebxdcPlace::Channel {
            room_id,
            channel_id,
            create_operation_id: RoomOperationId::from_bytes([0x23; 32]),
            bundle_origin: RoomOperationId::from_bytes([0x24; 32]),
        };
        let instance = channel.instance;
        let filler = format!("\"{}\"", "x".repeat(WEBXDC_MAX_UPDATE_BYTES - 2));
        let total = 2_200_u64;
        let mut outcomes = Vec::new();
        for descending in [false, true] {
            let temp = tempfile::tempdir().unwrap();
            let store = Store::open(Some(temp.path())).unwrap();
            let state = store.webxdc_state();
            assert!(state.insert_instance(test_key(), &channel).unwrap());
            let mut order: Vec<u64> = (1..=total).collect();
            if descending {
                order.reverse();
            }
            SHARE_INDEX_READS.with(|reads| reads.set(0));
            for batch in order.chunks(500) {
                let lanes: Vec<WebxdcLaneUpdate> = batch
                    .iter()
                    .map(|sequence| WebxdcLaneUpdate {
                        author_account: PEER,
                        author_device: DEVICE,
                        update: lane_update_with(instance, *sequence, filler.as_bytes()),
                        signed_at_ms: 1_000,
                    })
                    .collect();
                state
                    .apply_lane_updates(test_key(), ACCOUNT, &instance, &lanes)
                    .unwrap();
            }
            let reads = SHARE_INDEX_READS.with(std::cell::Cell::get);
            let (held, share) = peer_share(&store, &instance);
            outcomes.push((held, share, reads));
        }
        let (ascending, descending) = (&outcomes[0], &outcomes[1]);
        let held = ascending.0.len() as u64;
        assert!(held < total, "the share stops the author");
        assert_eq!(ascending.0, (1..=held).collect::<Vec<_>>());
        assert_eq!(descending.0, ascending.0, "the same rows in either order");
        assert_eq!(descending.1, ascending.1, "the same ledger in either order");
        assert_eq!(ascending.1.edge, held + 1);
        assert_eq!(ascending.2, 0, "in order, no index entry is read");
        assert!(
            descending.2 <= 2 * (total - held),
            "{} index reads for {} arrivals below a full share",
            descending.2,
            total - held
        );
    }

    /// Final audit 2026-12-10: the share is of live state, not a lifetime. An author device that
    /// filled its share sends a checkpoint: every earlier row of the device is released, its
    /// later updates are admitted again, and a late update naming the older checkpoint stays
    /// out. Every arrival order keeps the same rows and ledger.
    #[test]
    fn a_checkpoint_releases_its_author_device_s_earlier_rows_in_any_arrival_order() {
        let (room_id, channel_id) = (
            RoomId::from_bytes([0x21; 32]),
            RoomChannelId::from_bytes([0x22; 32]),
        );
        let mut channel = record();
        channel.instance = hub_core::webxdc::channel_instance_id(room_id, channel_id, PEER, &SALT);
        channel.place = WebxdcPlace::Channel {
            room_id,
            channel_id,
            create_operation_id: RoomOperationId::from_bytes([0x23; 32]),
            bundle_origin: RoomOperationId::from_bytes([0x24; 32]),
        };
        let instance = channel.instance;
        let filler = format!("\"{}\"", "x".repeat(WEBXDC_MAX_UPDATE_BYTES - 2));
        // 2,200 full-size updates are past the 32 MiB share; then a checkpoint and its tail.
        let filled = 2_200_u64;
        let checkpoint = filled + 1;
        let update = |sequence: u64| {
            let names = if sequence >= checkpoint {
                checkpoint
            } else {
                0
            };
            let body = hub_core::webxdc::DirectMessageAppUpdate::encode(
                instance,
                sequence,
                filler.as_bytes(),
                "",
                Vec::new(),
                names,
            )
            .unwrap();
            WebxdcLaneUpdate {
                author_account: PEER,
                author_device: DEVICE,
                update: hub_core::codec::decode_canonical_body(&body).unwrap(),
                signed_at_ms: 1_000,
            }
        };
        let ascending: Vec<u64> = (1..=checkpoint + 4).collect();
        let mut descending = ascending.clone();
        descending.reverse();
        let mut tail_first: Vec<u64> = (checkpoint + 1..=checkpoint + 4).collect();
        tail_first.extend(1..=checkpoint);
        let mut kept = Vec::new();
        for order in [ascending, descending, tail_first] {
            let temp = tempfile::tempdir().unwrap();
            let store = Store::open(Some(temp.path())).unwrap();
            let state = store.webxdc_state();
            assert!(state.insert_instance(test_key(), &channel).unwrap());
            let mut released = 0;
            for batch in order.chunks(500) {
                let lanes: Vec<WebxdcLaneUpdate> = batch.iter().map(|at| update(*at)).collect();
                released += state
                    .apply_lane_updates(test_key(), ACCOUNT, &instance, &lanes)
                    .unwrap()
                    .iter()
                    .filter(|outcome| **outcome == WebxdcUpdateOutcome::Released)
                    .count();
            }
            // A late update naming no checkpoint stays out.
            assert_eq!(
                state
                    .apply_lane_updates(test_key(), ACCOUNT, &instance, &[update(7)])
                    .unwrap(),
                [WebxdcUpdateOutcome::Released]
            );
            let (held, share) = peer_share(&store, &instance);
            let rows = state
                .updates(test_key(), ACCOUNT, &instance, 0, WEBXDC_UPDATE_PAGE)
                .unwrap();
            let mut stored: Vec<u64> = rows.iter().map(|row| row.author_serial).collect();
            stored.sort_unstable();
            assert_eq!(stored, held, "only the held rows are stored");
            assert!(rows.iter().all(|row| row.checkpoint == checkpoint));
            assert!(rows.iter().any(WebxdcUpdate::is_checkpoint));
            kept.push((held, share, released > 0));
        }
        assert_eq!(kept[0].0, (checkpoint..=checkpoint + 4).collect::<Vec<_>>());
        assert_eq!(kept[0].1.checkpoint, checkpoint);
        assert_eq!(kept[0].1.edge, 0, "the checkpoint cleared the edge");
        assert_eq!(kept[1].0, kept[0].0);
        assert_eq!(kept[1].1, kept[0].1, "the same ledger in descending order");
        assert!(kept[1].2, "the older rows arriving later are released");
        assert_eq!(kept[2].0, kept[0].0);
        assert_eq!(kept[2].1, kept[0].1, "the same ledger with the tail first");
    }

    /// Final audit 2026-12-10: this device's own share is told before it refuses: nearly full
    /// from three quarters, full once the largest update no longer fits, and a checkpoint is
    /// always admitted and opens the share again.
    #[test]
    fn the_own_share_warns_before_it_is_full_and_a_checkpoint_frees_it() {
        let (room_id, channel_id) = (
            RoomId::from_bytes([0x21; 32]),
            RoomChannelId::from_bytes([0x22; 32]),
        );
        let mut channel = record();
        channel.instance = hub_core::webxdc::channel_instance_id(room_id, channel_id, PEER, &SALT);
        channel.place = WebxdcPlace::Channel {
            room_id,
            channel_id,
            create_operation_id: RoomOperationId::from_bytes([0x23; 32]),
            bundle_origin: RoomOperationId::from_bytes([0x24; 32]),
        };
        let instance = channel.instance;
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let state = store.webxdc_state();
        assert!(state.insert_instance(test_key(), &channel).unwrap());
        let filler = format!("\"{}\"", "x".repeat(WEBXDC_MAX_UPDATE_BYTES - 2));
        let own = |sequence: u64, names: u64| {
            let body = hub_core::webxdc::DirectMessageAppUpdate::encode(
                instance,
                sequence,
                filler.as_bytes(),
                "",
                Vec::new(),
                names,
            )
            .unwrap();
            WebxdcLaneUpdate {
                author_account: ACCOUNT,
                author_device: DEVICE,
                update: hub_core::codec::decode_canonical_body(&body).unwrap(),
                signed_at_ms: 1_000,
            }
        };
        let share = || state.own_share(ACCOUNT, &instance, DEVICE).unwrap();
        assert_eq!(share().state(), WebxdcShareState::Open);
        let mut sequence = 0;
        let mut states = vec![WebxdcShareState::Open];
        // A hundred at a time: well under the quarter between the warning and the stop.
        while share().admits(WEBXDC_MAX_UPDATE_BYTES, false) {
            let batch: Vec<WebxdcLaneUpdate> = (sequence + 1..=sequence + 100)
                .map(|at| own(at, 0))
                .collect();
            sequence += 100;
            state
                .apply_lane_updates(test_key(), ACCOUNT, &instance, &batch)
                .unwrap();
            if states.last() != Some(&share().state()) {
                states.push(share().state());
            }
        }
        assert_eq!(
            states,
            [
                WebxdcShareState::Open,
                WebxdcShareState::NearlyFull,
                WebxdcShareState::Full
            ],
            "nearly full is told before full"
        );
        assert!(share().admits(WEBXDC_MAX_UPDATE_BYTES, true));
        sequence += 1;
        assert!(matches!(
            state
                .apply_lane_updates(test_key(), ACCOUNT, &instance, &[own(sequence, sequence)])
                .unwrap()
                .as_slice(),
            [WebxdcUpdateOutcome::Inserted { .. }]
        ));
        assert_eq!(share().checkpoint, sequence);
        assert_eq!(share().state(), WebxdcShareState::Open);
        assert_eq!(
            state
                .updates(test_key(), ACCOUNT, &instance, 0, WEBXDC_UPDATE_PAGE)
                .unwrap()
                .len(),
            1
        );
    }

    /// HUNT-apps-7b: an app room row that no longer decodes starts fresh and is built again,
    /// but this device's next lane sequence still follows the ones it already signed, so no
    /// member ever refuses its next update as a conflict.
    #[test]
    fn a_lane_row_built_again_never_reissues_a_sequence() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let state = store.webxdc_state();
        let mut room = record();
        room.place = app_room_place(1, 0x41);
        room.instance = hub_core::webxdc::app_room_instance_id(
            RoomId::from_bytes([0x31; 32]),
            RoomChannelId::from_bytes([0x32; 32]),
            1,
        );
        let instance = room.instance;
        state.put_app_room_instance(test_key(), &room).unwrap();
        state
            .apply_lane_updates(
                test_key(),
                ACCOUNT,
                &instance,
                &[WebxdcLaneUpdate {
                    author_account: ACCOUNT,
                    author_device: DEVICE,
                    update: lane_update(instance, 5),
                    signed_at_ms: 1_000,
                }],
            )
            .unwrap();
        {
            let write = crate::durable_write(&store.database()).unwrap();
            write
                .open_table(schema::WEBXDC_INSTANCES)
                .unwrap()
                .insert(
                    instance_key(ACCOUNT, &instance).as_slice(),
                    [9_u8].as_slice(),
                )
                .unwrap();
            write.commit().unwrap();
        }
        assert!(state.instance(ACCOUNT, &instance).unwrap().is_none());
        assert!(
            state
                .updates(test_key(), ACCOUNT, &instance, 0, 10)
                .unwrap()
                .is_empty()
        );
        state.put_app_room_instance(test_key(), &room).unwrap();
        assert_eq!(
            state
                .take_lane_sequence(ACCOUNT, &instance, DEVICE, None)
                .unwrap(),
            6
        );
    }

    /// HUNT-apps-6: a row whose id its place does not derive is never written, so an id one
    /// place claims never shadows another place's app; a DM carrying one stays a plain DM.
    #[test]
    fn an_instance_id_its_place_does_not_derive_is_never_written() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let state = store.webxdc_state();
        let mut squatter = record();
        squatter.instance = hub_core::webxdc::app_room_instance_id(
            RoomId::from_bytes([0x31; 32]),
            RoomChannelId::from_bytes([0x32; 32]),
            1,
        );
        assert!(!state.insert_instance(test_key(), &squatter).unwrap());
        assert!(
            state
                .instance(ACCOUNT, &squatter.instance)
                .unwrap()
                .is_none()
        );
        let mut stranger = record();
        stranger.created_by = AccountId::from_bytes([0x99; 32]);
        assert!(!state.insert_instance(test_key(), &stranger).unwrap());
        assert!(state.insert_instance(test_key(), &record()).unwrap());
    }

    /// Webxdc S6r2: the opened mark survives a reopen of the store and goes with its room.
    #[test]
    fn an_opened_app_room_is_remembered_until_it_is_forgotten() {
        let temp = tempfile::tempdir().unwrap();
        let room = RoomId::from_bytes([0x41; 32]);
        let other = RoomId::from_bytes([0x42; 32]);
        let (game, chess) = (
            RoomChannelId::from_bytes([0x43; 32]),
            RoomChannelId::from_bytes([0x44; 32]),
        );
        {
            let store = Store::open(Some(temp.path())).unwrap();
            let state = store.webxdc_state();
            assert!(!state.app_room_opened(room, game).unwrap());
            state.mark_app_room_opened(room, game).unwrap();
            state.mark_app_room_opened(room, game).unwrap();
            state.mark_app_room_opened(room, chess).unwrap();
            state.mark_app_room_opened(other, game).unwrap();
        }
        let store = Store::open(Some(temp.path())).unwrap();
        let state = store.webxdc_state();
        assert!(
            state.app_room_opened(room, game).unwrap(),
            "kept across a restart"
        );
        state.forget_app_rooms_opened(room, Some(chess)).unwrap();
        assert!(!state.app_room_opened(room, chess).unwrap());
        assert!(state.app_room_opened(room, game).unwrap());
        state.forget_app_rooms_opened(room, None).unwrap();
        assert!(!state.app_room_opened(room, game).unwrap());
        assert!(
            state.app_room_opened(other, game).unwrap(),
            "another Space keeps its marks"
        );
    }

    fn app_room_place(lane: u8, pin: u8) -> WebxdcPlace {
        WebxdcPlace::AppRoom {
            room_id: RoomId::from_bytes([0x31; 32]),
            channel_id: RoomChannelId::from_bytes([0x32; 32]),
            state_epoch: u32::from(lane),
            lane_id: RoomOperationId::from_bytes([lane; 32]),
            pin_operation_id: RoomOperationId::from_bytes([pin; 32]),
            bundle_hash: [pin; 32],
            bundle_create: RoomOperationId::from_bytes([0x35; 32]),
            bundle_origin: RoomOperationId::from_bytes([0x36; 32]),
        }
    }

    /// F2 (review 5.1), YI-2: an author device's share is a stop. Past it a new update of that
    /// device in sequence order is refused as `Full`, and no stored row is deleted: the first
    /// update is still there, every one dedupes.
    #[test]
    fn no_stored_update_is_ever_deleted_at_the_quota() {
        let (store, _temp) = open();
        let payload = format!("\"{}\"", "x".repeat(15_000));
        let mut serial = 0;
        let full = loop {
            serial += 1;
            let outcome = store
                .webxdc_state()
                .append_update(
                    test_key(),
                    ACCOUNT,
                    &INSTANCE,
                    ACCOUNT,
                    DEVICE,
                    serial,
                    payload.as_bytes().to_vec(),
                    String::new(),
                    Vec::new(),
                    100,
                    None,
                )
                .unwrap();
            if outcome == WebxdcUpdateOutcome::Full {
                break serial;
            }
            assert!(matches!(outcome, WebxdcUpdateOutcome::Inserted { .. }));
        };
        let held = |store: &Store| {
            let mut count = 0;
            let mut after = 0;
            loop {
                let page = store
                    .webxdc_state()
                    .updates(test_key(), ACCOUNT, &INSTANCE, after, WEBXDC_UPDATE_PAGE)
                    .unwrap();
                let Some(last) = page.last() else { break };
                after = last.local_serial;
                count += page.len();
            }
            count
        };
        assert_eq!(held(&store), full as usize - 1);
        let first = store
            .webxdc_state()
            .updates(test_key(), ACCOUNT, &INSTANCE, 0, 1)
            .unwrap();
        assert_eq!(
            first[0].author_serial, 1,
            "the head of the log is never cut"
        );
        assert_eq!(
            append_at(&store, ACCOUNT, DEVICE, 1, 100),
            WebxdcUpdateOutcome::Conflict
        );
        assert_eq!(held(&store), full as usize - 1);
    }

    /// Forward behaviour: 0.0.2 runs only mode 0. An instance in any other mode, or one naming
    /// a field or update this build cannot read, is kept whole (its row, its updates) and reads
    /// as one this build does not run, so the host never opens it in the wrong mode.
    #[test]
    fn an_instance_in_a_mode_this_build_does_not_run_is_kept_and_not_run() {
        use hub_core::webxdc_records::AppMode;
        assert!(record().runs_in_this_build());
        for code in [1_u8, 2, 0x80] {
            let (store, _temp) = open();
            let mut newer = record();
            newer.instance = hub_core::webxdc::dm_instance_id(PEER, ACCOUNT, &[0x17; 32]);
            newer.salt = [0x17; 32];
            newer.mode = WebxdcMode::of(AppMode::from_code(code));
            assert!(
                store
                    .webxdc_state()
                    .insert_instance(test_key(), &newer)
                    .unwrap()
            );
            let held = store
                .webxdc_state()
                .instance(ACCOUNT, &newer.instance)
                .unwrap()
                .expect("the row is kept");
            assert_eq!(held.mode.mode, code);
            assert!(!held.runs_in_this_build(), "mode {code}");
        }
        let mut unreadable = record();
        unreadable.mode.needs_newer_app = true;
        assert!(!unreadable.runs_in_this_build());
    }

    /// Compaction in a DM (contract 4.2): a friend's update that arrives before the carried
    /// state waits for it; the carry is delivered first, the update right after.
    #[test]
    fn a_dm_instance_with_a_carry_delivers_it_first() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let state = store.webxdc_state();
        let blob = br#"{"board":[9]}"#.to_vec();
        let mut carried = record();
        carried.mode.carry = Some(WebxdcCarry {
            source: WebxdcCarrySource::Attachment {
                content_id: ContentId::from_bytes([0x44; 32]),
            },
            hash: *blake3::hash(&blob).as_bytes(),
            size: blob.len() as u64,
            author_account: PEER,
            author_device: DEVICE,
            applied: false,
        });
        state.insert_instance(test_key(), &carried).unwrap();
        assert_eq!(
            state
                .append_update(
                    test_key(),
                    ACCOUNT,
                    &INSTANCE,
                    PEER,
                    DEVICE,
                    1,
                    br#"{"move":1}"#.to_vec(),
                    String::new(),
                    Vec::new(),
                    10,
                    Some(10),
                )
                .unwrap(),
            WebxdcUpdateOutcome::Pending,
            "nothing is stored before the carry"
        );
        assert!(
            state
                .updates(test_key(), ACCOUNT, &INSTANCE, 0, 10)
                .unwrap()
                .is_empty()
        );
        assert!(
            state
                .apply_carry(test_key(), ACCOUNT, &INSTANCE, blob.clone(), 20)
                .unwrap()
        );
        let rows = state
            .updates(test_key(), ACCOUNT, &INSTANCE, 0, 10)
            .unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows[0].carry && rows[0].payload == blob);
        assert_eq!(
            (rows[1].author_serial, rows[1].payload.clone()),
            (1, br#"{"move":1}"#.to_vec())
        );
    }

    /// Review 5.8: an app room's row follows its pin and its lane; it is never removed from
    /// one device, so it never starts fresh with reused sequences.
    #[test]
    fn an_app_room_row_cannot_be_removed() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let state = store.webxdc_state();
        let mut room = record();
        room.place = app_room_place(1, 0x41);
        room.instance = hub_core::webxdc::app_room_instance_id(
            RoomId::from_bytes([0x31; 32]),
            RoomChannelId::from_bytes([0x32; 32]),
            1,
        );
        state.put_app_room_instance(test_key(), &room).unwrap();
        assert!(matches!(
            state.remove_instance(ACCOUNT, &room.instance),
            Err(WebxdcStateError::AppRoomNotRemovable)
        ));
        assert!(state.instance(ACCOUNT, &room.instance).unwrap().is_some());
    }

    /// Compaction: the carry is the instance's first row, sequence 0, authored as the carry's
    /// author; a blob whose hash or size differs is refused; it applies once.
    #[test]
    fn a_carry_is_the_first_row_and_applies_once() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let state = store.webxdc_state();
        let blob = br#"{"board":[1,2,3]}"#.to_vec();
        let mut carried = record();
        carried.mode.carry = Some(WebxdcCarry {
            source: WebxdcCarrySource::Attachment {
                content_id: ContentId::from_bytes([0x44; 32]),
            },
            hash: *blake3::hash(&blob).as_bytes(),
            size: blob.len() as u64,
            author_account: PEER,
            author_device: DEVICE,
            applied: false,
        });
        state.insert_instance(test_key(), &carried).unwrap();
        assert!(
            state
                .instance(ACCOUNT, &INSTANCE)
                .unwrap()
                .unwrap()
                .mode
                .waiting_for_state()
        );
        assert!(matches!(
            state.apply_carry(test_key(), ACCOUNT, &INSTANCE, b"{}".to_vec(), 5),
            Err(WebxdcStateError::InvalidUpdate)
        ));
        assert!(
            state
                .apply_carry(test_key(), ACCOUNT, &INSTANCE, blob.clone(), 5)
                .unwrap()
        );
        assert!(
            !state
                .apply_carry(test_key(), ACCOUNT, &INSTANCE, blob.clone(), 6)
                .unwrap()
        );
        let rows = state
            .updates(test_key(), ACCOUNT, &INSTANCE, 0, 10)
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].carry);
        assert_eq!((rows[0].author_account, rows[0].author_serial), (PEER, 0));
        assert_eq!(rows[0].payload, blob);
        assert!(
            !state
                .instance(ACCOUNT, &INSTANCE)
                .unwrap()
                .unwrap()
                .mode
                .waiting_for_state()
        );
    }

    /// Webxdc S6: a new pin in the same state epoch (an upgrade) keeps the
    /// app room's updates and sequences and takes the new bundle; a row of
    /// another epoch under the same id is never taken over.
    #[test]
    fn an_app_room_upgrade_in_the_same_epoch_keeps_its_state() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let state = store.webxdc_state();
        let mut room = record();
        room.place = app_room_place(1, 0x41);
        room.instance = hub_core::webxdc::app_room_instance_id(
            RoomId::from_bytes([0x31; 32]),
            RoomChannelId::from_bytes([0x32; 32]),
            1,
        );
        let instance = room.instance;
        assert_eq!(
            state.put_app_room_instance(test_key(), &room).unwrap(),
            (room.clone(), true)
        );
        assert!(matches!(
            state
                .apply_lane_updates(
                    test_key(),
                    ACCOUNT,
                    &instance,
                    &[WebxdcLaneUpdate {
                        author_account: ACCOUNT,
                        author_device: DEVICE,
                        update: lane_update(instance, 1),
                        signed_at_ms: 1_000,
                    }],
                )
                .unwrap()
                .as_slice(),
            [WebxdcUpdateOutcome::Inserted { .. }]
        ));

        let mut upgrade = room.clone();
        upgrade.place = app_room_place(1, 0x42);
        upgrade.manifest_name = "Checklist 2".to_owned();
        let (held, fresh) = state.put_app_room_instance(test_key(), &upgrade).unwrap();
        assert!(!fresh);
        assert_eq!(held.place, upgrade.place);
        assert_eq!(held.manifest_name, "Checklist 2");
        assert_eq!(held.next_serial, 2);
        assert_eq!(
            state
                .updates(test_key(), ACCOUNT, &instance, 0, 10)
                .unwrap()
                .len(),
            1
        );

        let mut other_epoch = room;
        other_epoch.place = app_room_place(2, 0x43);
        assert!(matches!(
            state.put_app_room_instance(test_key(), &other_epoch),
            Err(WebxdcStateError::UnknownInstance)
        ));
    }

    fn open() -> (Store, tempfile::TempDir) {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        store
            .webxdc_state()
            .insert_instance(test_key(), &record())
            .unwrap();
        (store, temp)
    }

    fn append(store: &Store, device: DeviceId, serial: u64, payload: &str) -> WebxdcUpdateOutcome {
        store
            .webxdc_state()
            .append_update(
                test_key(),
                ACCOUNT,
                &INSTANCE,
                PEER,
                device,
                serial,
                payload.as_bytes().to_vec(),
                "note".to_owned(),
                Vec::new(),
                100,
                Some(100),
            )
            .unwrap()
    }

    fn append_at(
        store: &Store,
        author: AccountId,
        device: DeviceId,
        serial: u64,
        at_ms: u64,
    ) -> WebxdcUpdateOutcome {
        store
            .webxdc_state()
            .append_update(
                test_key(),
                ACCOUNT,
                &INSTANCE,
                author,
                device,
                serial,
                br#"{"n":1}"#.to_vec(),
                "note".to_owned(),
                Vec::new(),
                at_ms,
                Some(at_ms),
            )
            .unwrap()
    }

    #[test]
    fn update_payloads_and_summaries_are_sealed_at_rest() {
        let (store, _temp) = open();
        assert!(matches!(
            append(&store, DEVICE, 1, r#"{"secret":"vote"}"#),
            WebxdcUpdateOutcome::Inserted { .. }
        ));
        let read = store.database().begin_read().unwrap();
        let row = read
            .open_table(schema::WEBXDC_UPDATES)
            .unwrap()
            .get(update_key(ACCOUNT, &INSTANCE, 1).as_slice())
            .unwrap()
            .unwrap()
            .value()
            .to_vec();
        let text = String::from_utf8_lossy(&row);
        assert!(
            !text.contains("secret") && !text.contains("vote"),
            "the app payload is plaintext at rest"
        );
        assert!(
            !text.contains("note"),
            "the app summary is plaintext at rest"
        );
        let updates = store
            .webxdc_state()
            .updates(test_key(), ACCOUNT, &INSTANCE, 0, 10)
            .unwrap();
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].payload, br#"{"secret":"vote"}"#.to_vec());
        assert_eq!(updates[0].summary, "note");
    }

    fn append_pending(
        store: &Store,
        instance: WebxdcInstanceId,
        payload: Vec<u8>,
        at_ms: u64,
    ) -> Result<WebxdcUpdateOutcome, WebxdcStateError> {
        store.webxdc_state().append_update(
            test_key(),
            ACCOUNT,
            &instance,
            PEER,
            DEVICE,
            1,
            payload,
            String::new(),
            Vec::new(),
            at_ms,
            Some(at_ms),
        )
    }

    fn pending_rows(store: &Store) -> usize {
        let read = store.database().begin_read().unwrap();
        read.open_table(schema::WEBXDC_PENDING_UPDATES)
            .unwrap()
            .iter()
            .unwrap()
            .count()
    }

    /// Review H2: the instance id is the sender's choice, so a fresh id per update must not
    /// widen the buffer: one friend's waiting rows are bounded across every id it names.
    #[test]
    fn one_friend_cannot_buffer_past_its_bound_with_fresh_instance_ids() {
        let (store, _temp) = open();
        let bound = crate::webxdc_state::WEBXDC_PENDING_UPDATES_PER_AUTHOR;
        for index in 0..bound {
            let instance = [
                0x60,
                u8::try_from(index).unwrap(),
                1,
                1,
                1,
                1,
                1,
                1,
                1,
                1,
                1,
                1,
                1,
                1,
                1,
                1,
            ];
            assert_eq!(
                append_pending(&store, instance, br#"{"n":1}"#.to_vec(), 1_000).unwrap(),
                WebxdcUpdateOutcome::Pending,
                "update {index} waits for its instance"
            );
        }
        // HUNT-apps-1: refused before its receipt, so the sender offers it again later.
        assert!(
            matches!(
                append_pending(&store, [0x61; 16], br#"{"n":1}"#.to_vec(), 1_000),
                Err(WebxdcStateError::WaitingFull)
            ),
            "a new instance id does not open a new buffer"
        );
        assert_eq!(pending_rows(&store), bound);
    }

    /// Review H2: the friend's waiting bytes are bounded too, across instance ids.
    #[test]
    fn one_friends_waiting_bytes_are_bounded_across_instance_ids() {
        let (store, _temp) = open();
        let big = format!("\"{}\"", "x".repeat(15_000)).into_bytes();
        let mut waiting = 0_usize;
        for index in 0..crate::webxdc_state::WEBXDC_PENDING_UPDATES_PER_AUTHOR {
            let instance = [
                0x62,
                u8::try_from(index).unwrap(),
                1,
                1,
                1,
                1,
                1,
                1,
                1,
                1,
                1,
                1,
                1,
                1,
                1,
                1,
            ];
            match append_pending(&store, instance, big.clone(), 1_000) {
                Ok(WebxdcUpdateOutcome::Pending) => waiting += 1,
                Err(WebxdcStateError::WaitingFull) => break,
                other => panic!("unexpected {other:?}"),
            }
        }
        assert!(
            waiting * 15_000 <= crate::webxdc_state::WEBXDC_PENDING_BYTES_PER_AUTHOR,
            "{waiting} large rows passed the byte bound"
        );
        assert!(waiting < crate::webxdc_state::WEBXDC_PENDING_UPDATES_PER_AUTHOR);
        assert_eq!(pending_rows(&store), waiting);
    }

    /// Review H2: an expired waiting row is swept without its instance ever being touched.
    #[test]
    fn the_sweep_deletes_expired_waiting_rows_of_untouched_instances() {
        let (store, _temp) = open();
        assert_eq!(
            append_pending(&store, [0x63; 16], br#"{"n":1}"#.to_vec(), 1_000).unwrap(),
            WebxdcUpdateOutcome::Pending
        );
        assert_eq!(
            store
                .webxdc_state()
                .sweep_expired_pending(ACCOUNT, 1_000 + WEBXDC_PENDING_UPDATE_TTL_MS)
                .unwrap(),
            0,
            "a row inside its TTL stays"
        );
        assert_eq!(
            store
                .webxdc_state()
                .sweep_expired_pending(ACCOUNT, 1_001 + WEBXDC_PENDING_UPDATE_TTL_MS)
                .unwrap(),
            1
        );
        assert_eq!(pending_rows(&store), 0);
    }

    /// Review H2: a friend no longer accepted (blocked or removed) loses its waiting rows; this
    /// account's own waiting rows stay.
    #[test]
    fn a_friend_no_longer_accepted_loses_its_waiting_rows() {
        let (store, _temp) = open();
        assert_eq!(
            append_pending(&store, [0x64; 16], br#"{"n":1}"#.to_vec(), 1_000).unwrap(),
            WebxdcUpdateOutcome::Pending
        );
        assert_eq!(
            store
                .webxdc_state()
                .append_update(
                    test_key(),
                    ACCOUNT,
                    &[0x65; 16],
                    ACCOUNT,
                    DEVICE,
                    1,
                    br#"{"n":1}"#.to_vec(),
                    String::new(),
                    Vec::new(),
                    1_000,
                    None,
                )
                .unwrap(),
            WebxdcUpdateOutcome::Pending
        );
        let write = crate::durable_write(&store.database()).unwrap();
        let accepted = std::collections::BTreeSet::new();
        reclaim_pending_in_write(&write, ACCOUNT, &accepted, 1_000).unwrap();
        write.commit().unwrap();
        assert_eq!(pending_rows(&store), 1, "only the own row stays");
        assert_eq!(
            store
                .webxdc_state()
                .pending_updates(test_key(), ACCOUNT, &[0x65; 16])
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn pending_updates_are_bounded_per_friend_and_all_apply_when_the_instance_lands() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let key = test_key().clone();
        let burst = crate::webxdc_state::WEBXDC_PENDING_UPDATES_PER_INSTANCE as u64;
        for serial in 1..=burst {
            assert_eq!(
                append_at(&store, PEER, DEVICE, serial, 1_000),
                WebxdcUpdateOutcome::Pending,
                "serial {serial} waits for the instance"
            );
            assert_eq!(
                store
                    .webxdc_state()
                    .pending_updates(test_key(), ACCOUNT, &INSTANCE)
                    .unwrap()
                    .len() as u64,
                serial,
                "serial {serial} is buffered"
            );
        }
        assert!(
            matches!(
                store.webxdc_state().append_update(
                    test_key(),
                    ACCOUNT,
                    &INSTANCE,
                    PEER,
                    DEVICE,
                    burst + 1,
                    br#"{"n":1}"#.to_vec(),
                    String::new(),
                    Vec::new(),
                    1_000,
                    Some(1_000),
                ),
                Err(WebxdcStateError::WaitingFull)
            ),
            "the friend's pending buffer is bounded, before the receipt"
        );
        let write = crate::durable_write(&store.database()).unwrap();
        insert_instance_in_write_at(&write, &key, &record(), 1_000).unwrap();
        write.commit().unwrap();
        assert_eq!(
            store
                .webxdc_state()
                .updates(test_key(), ACCOUNT, &INSTANCE, 0, 100)
                .unwrap()
                .len(),
            burst as usize,
            "every waiting update is applied"
        );
        assert!(
            store
                .webxdc_state()
                .pending_updates(test_key(), ACCOUNT, &INSTANCE)
                .unwrap()
                .is_empty(),
            "the waiting rows are consumed"
        );
    }

    #[test]
    fn a_waiting_update_past_its_ttl_is_deleted_instead_of_applied() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let key = test_key().clone();
        assert_eq!(
            append_at(&store, PEER, DEVICE, 1, 1_000),
            WebxdcUpdateOutcome::Pending
        );
        let write = crate::durable_write(&store.database()).unwrap();
        insert_instance_in_write_at(
            &write,
            &key,
            &record(),
            1_000 + crate::webxdc_state::WEBXDC_PENDING_UPDATE_TTL_MS + 1,
        )
        .unwrap();
        write.commit().unwrap();
        assert!(
            store
                .webxdc_state()
                .updates(test_key(), ACCOUNT, &INSTANCE, 0, 100)
                .unwrap()
                .is_empty(),
            "an expired waiting update is not applied"
        );
        assert!(
            store
                .webxdc_state()
                .pending_updates(test_key(), ACCOUNT, &INSTANCE)
                .unwrap()
                .is_empty(),
            "the expired row is deleted"
        );
    }

    fn friend_update(
        store: &Store,
        serial: u64,
        received: u64,
        signed: u64,
    ) -> WebxdcUpdateOutcome {
        store
            .webxdc_state()
            .append_update(
                test_key(),
                ACCOUNT,
                &INSTANCE,
                PEER,
                DEVICE,
                serial,
                br#"{"n":1}"#.to_vec(),
                String::new(),
                Vec::new(),
                received,
                Some(signed),
            )
            .unwrap()
    }

    /// HUNT-apps-1/2, review 5.2: a friend's DM updates keep their author device's sliding
    /// window on signed time, judged in sequence order: every device keeps the same set in any
    /// arrival order, however late the updates arrive; an update past the window is dropped
    /// and counted, and a successor that arrives first waits for its predecessor.
    #[test]
    fn a_friends_pace_is_judged_on_signed_time_in_any_arrival_order() {
        let burst = hub_core::webxdc_records::APP_UPDATE_PACE.burst as u64;
        // A burst at once, then one a second: exactly the pace.
        let signed = |serial: u64| {
            if serial <= burst {
                1
            } else {
                60_001 + (serial - burst - 1) * 1_000
            }
        };
        let mut kept = Vec::new();
        for swapped in [false, true] {
            let (store, _temp) = open();
            let mut serials: Vec<u64> = (1..=200).collect();
            if swapped {
                for pair in serials.chunks_mut(2) {
                    pair.reverse();
                }
            }
            // All of them arrive weeks later.
            let arrived = 40 * 24 * 60 * 60 * 1000;
            for serial in &serials {
                let outcome = friend_update(&store, *serial, arrived, signed(*serial));
                assert!(
                    matches!(
                        outcome,
                        WebxdcUpdateOutcome::Inserted { .. } | WebxdcUpdateOutcome::Pending
                    ),
                    "{serial}: {outcome:?}"
                );
            }
            // One past the pace: signed a second too early.
            assert_eq!(
                friend_update(&store, 201, arrived, signed(201) - 1_000),
                WebxdcUpdateOutcome::TooFast
            );
            // Judged once: a copy of it later is still out.
            assert_eq!(
                friend_update(&store, 201, arrived, signed(201) - 1_000),
                WebxdcUpdateOutcome::TooFast
            );
            let record = store
                .webxdc_state()
                .instance(ACCOUNT, &INSTANCE)
                .unwrap()
                .unwrap();
            assert_eq!(record.dropped_updates, 1);
            let mut held: Vec<u64> = store
                .webxdc_state()
                .updates(test_key(), ACCOUNT, &INSTANCE, 0, 1_000)
                .unwrap()
                .into_iter()
                .map(|update| update.author_serial)
                .collect();
            held.sort_unstable();
            kept.push(held);
        }
        assert_eq!(kept[0], kept[1]);
        assert_eq!(kept[0].len(), 200);
    }

    /// Review 5.2: the window slides; it never accumulates. A week-old instance admits no more
    /// than a burst at once.
    #[test]
    fn a_dm_authors_burst_is_judged_on_a_sliding_window() {
        let (store, _temp) = open();
        let burst = hub_core::webxdc_records::APP_UPDATE_PACE.burst as u64;
        let week = 7 * 24 * 60 * 60 * 1000;
        let outcomes: Vec<_> = (1..=burst + 40)
            .map(|serial| friend_update(&store, serial, week, week))
            .collect();
        let admitted = outcomes
            .iter()
            .filter(|outcome| matches!(outcome, WebxdcUpdateOutcome::Inserted { .. }))
            .count() as u64;
        assert_eq!(admitted, burst);
        assert!(
            outcomes[burst as usize..]
                .iter()
                .all(|outcome| *outcome == WebxdcUpdateOutcome::TooFast)
        );
        // A window later it writes again.
        assert!(matches!(
            friend_update(&store, burst + 41, week + 60_000, week + 60_000),
            WebxdcUpdateOutcome::Inserted { .. }
        ));
    }

    /// An update its author wrote while this account blocked it is never applied, not even
    /// after the unblock, but it is judged in its place: the author's later updates do not wait
    /// for it, whichever arrives first.
    #[test]
    fn an_update_written_during_a_block_is_judged_out_and_never_holds_up_the_next() {
        for successor_first in [false, true] {
            let (store, _temp) = open();
            let write = store.database().begin_write().unwrap();
            crate::account_blocks::record_intervals_in_write(
                &write,
                ACCOUNT,
                &std::collections::BTreeMap::from([(
                    PEER,
                    vec![hub_viewbase::BlockInterval {
                        block_operation_id: hub_core::ids::OperationId::from_bytes([3; 32]),
                        blocked_at_ms: 1_000,
                        unblocked_at_ms: Some(2_000),
                    }],
                )]),
            )
            .unwrap();
            write.commit().unwrap();
            let arrived = 10_000;
            assert!(matches!(
                friend_update(&store, 1, arrived, 500),
                WebxdcUpdateOutcome::Inserted { .. }
            ));
            if successor_first {
                assert_eq!(
                    friend_update(&store, 3, arrived, 2_500),
                    WebxdcUpdateOutcome::Pending
                );
                assert_eq!(
                    friend_update(&store, 2, arrived, 1_500),
                    WebxdcUpdateOutcome::WrittenWhileBlocked
                );
            } else {
                assert_eq!(
                    friend_update(&store, 2, arrived, 1_500),
                    WebxdcUpdateOutcome::WrittenWhileBlocked
                );
                assert!(matches!(
                    friend_update(&store, 3, arrived, 2_500),
                    WebxdcUpdateOutcome::Inserted { .. }
                ));
            }
            // Judged once: a copy of it later is still out.
            assert_eq!(
                friend_update(&store, 2, arrived, 1_500),
                WebxdcUpdateOutcome::TooFast
            );
            let mut held: Vec<u64> = store
                .webxdc_state()
                .updates(test_key(), ACCOUNT, &INSTANCE, 0, 100)
                .unwrap()
                .into_iter()
                .map(|update| update.author_serial)
                .collect();
            held.sort_unstable();
            assert_eq!(held, vec![1, 3], "successor first: {successor_first}");
        }
    }

    /// A signed time ahead of this device's clock counts only up to the allowed skew.
    #[test]
    fn a_future_signed_time_buys_no_pace() {
        let (store, _temp) = open();
        let burst = hub_core::webxdc_records::APP_UPDATE_PACE.burst as u64;
        for serial in 1..=burst {
            assert!(matches!(
                friend_update(&store, serial, 2, 10_000_000 + serial * 1_000_000),
                WebxdcUpdateOutcome::Inserted { .. }
            ));
        }
        assert_eq!(
            friend_update(&store, burst + 1, 2, 10_000_000_000),
            WebxdcUpdateOutcome::TooFast
        );
    }

    /// The author's own window is judged as a receiver judges it: a signed time past this
    /// device's clock and the allowed skew counts only up to that bound, so a raw future time
    /// (a clock that stepped back, a caller's bad stamp) cannot hold the author back for long.
    #[test]
    fn the_author_pace_counts_no_time_past_the_clock_and_the_skew() {
        let now = 1_000_000_000_000_u64;
        let burst = hub_core::webxdc_records::APP_UPDATE_PACE.burst;
        let window = hub_core::webxdc_records::APP_UPDATE_PACE.window_ms();
        // A full window of updates all stamped a year ahead.
        let far = now + 365 * 24 * 3_600_000;
        let times = vec![far; burst];
        let retry = author_paced_until(&times, far, now).expect("a full window paces");
        assert_eq!(retry, now + ALLOWED_CLOCK_SKEW_MS + window);
        // The next update signed now is paced only until that bounded instant, not a year.
        assert_eq!(author_paced_until(&times, now, now), Some(retry));
        // A window of honest, recent times is unchanged by the clamp.
        let recent: Vec<u64> = (0..burst as u64).map(|age| now - age * 100).collect();
        assert_eq!(
            author_paced_until(&recent, now, now),
            hub_core::webxdc_records::APP_UPDATE_PACE
                .free_at(&recent)
                .filter(|free_at| now < *free_at)
        );
        // A short window never paces.
        assert_eq!(author_paced_until(&times[..burst - 1], now, now), None);
    }

    /// What the write stores is clamped too: a future stamp enters the window as the bound.
    #[test]
    fn a_future_stamped_authored_update_enters_the_window_clamped() {
        let (store, _temp) = open();
        let now = hub_core::time::unix_now_ms_saturating();
        let write = crate::durable_write(&store.database()).unwrap();
        note_dm_author_update_in_write(&write, ACCOUNT, &INSTANCE, DEVICE, now + 10 * 86_400_000)
            .unwrap();
        let (_, times) =
            dm_pace_in_write(&write, &cursor_key(ACCOUNT, &INSTANCE, ACCOUNT, DEVICE)).unwrap();
        write.commit().unwrap();
        assert_eq!(times.len(), 1);
        assert!(times[0] <= hub_core::time::unix_now_ms_saturating() + ALLOWED_CLOCK_SKEW_MS);
    }

    #[test]
    fn the_local_author_is_never_paced_here() {
        let (store, _temp) = open();
        let burst = hub_core::webxdc_records::APP_UPDATE_PACE.burst as u64;
        for serial in 1..=burst + 10 {
            assert!(
                matches!(
                    append_at(&store, ACCOUNT, DEVICE, serial, 1_000),
                    WebxdcUpdateOutcome::Inserted { .. }
                ),
                "the user's own update {serial} is paced by its host, never dropped here"
            );
        }
    }

    #[test]
    fn updates_keep_arrival_order_and_dedupe_by_author_and_sequence() {
        let (store, _temp) = open();
        assert_eq!(
            append(&store, DEVICE, 1, r#"{"n":1}"#),
            WebxdcUpdateOutcome::Inserted { serial: 1 }
        );
        assert_eq!(
            append(&store, DEVICE, 2, r#"{"n":2}"#),
            WebxdcUpdateOutcome::Inserted { serial: 2 }
        );
        // The same author sequence with the same body is a no-op.
        assert_eq!(
            append(&store, DEVICE, 2, r#"{"n":2}"#),
            WebxdcUpdateOutcome::Duplicate
        );
        // The same author sequence with another body is a fork.
        assert_eq!(
            append(&store, DEVICE, 2, r#"{"n":9}"#),
            WebxdcUpdateOutcome::Conflict
        );
        let updates = store
            .webxdc_state()
            .updates(test_key(), ACCOUNT, &INSTANCE, 1, 10)
            .unwrap();
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].local_serial, 2);
        assert_eq!(updates[0].author_serial, 2);
        assert_eq!(updates[0].author_device, DEVICE);
        let record = store
            .webxdc_state()
            .instance(ACCOUNT, &INSTANCE)
            .unwrap()
            .unwrap();
        assert_eq!(record.next_serial, 3);
    }

    #[test]
    fn only_the_instances_two_accounts_may_write() {
        let (store, _temp) = open();
        let outcome = store.webxdc_state().append_update(
            test_key(),
            ACCOUNT,
            &INSTANCE,
            AccountId::from_bytes([0x99; 32]),
            DEVICE,
            1,
            b"{}".to_vec(),
            String::new(),
            Vec::new(),
            100,
            Some(100),
        );
        assert!(matches!(
            outcome,
            Err(WebxdcStateError::AuthorNotInConversation)
        ));
        assert!(
            store
                .webxdc_state()
                .updates(test_key(), ACCOUNT, &INSTANCE, 0, 10)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn cursors_keep_the_newest_sequence_per_author_device() {
        let (store, _temp) = open();
        // The account's own devices: sequences out of order, never paced here.
        append_at(&store, ACCOUNT, DEVICE, 4, 100);
        append_at(&store, ACCOUNT, DEVICE, 2, 100);
        append_at(&store, ACCOUNT, OTHER_DEVICE, 7, 100);
        let mut cursors = store.webxdc_state().cursors(ACCOUNT, &INSTANCE).unwrap();
        cursors.sort_by_key(|entry| entry.device);
        assert_eq!(
            cursors,
            vec![
                WebxdcSeen {
                    account: ACCOUNT,
                    device: DEVICE,
                    serial: 4,
                },
                WebxdcSeen {
                    account: ACCOUNT,
                    device: OTHER_DEVICE,
                    serial: 7,
                },
            ]
        );
    }

    /// Review 5.9: two devices receive A and B in opposite orders and store the same `seen`
    /// for B, the author's signed claim, including a claim of an update neither holds.
    #[test]
    fn seen_is_stored_as_signed_whatever_arrived_first() {
        let claim = vec![
            WebxdcSeen {
                account: PEER,
                device: DEVICE,
                serial: 1,
            },
            WebxdcSeen {
                account: PEER,
                device: OTHER_DEVICE,
                serial: 9,
            },
        ];
        let append_b = |store: &Store| {
            store
                .webxdc_state()
                .append_update(
                    test_key(),
                    ACCOUNT,
                    &INSTANCE,
                    PEER,
                    DEVICE,
                    2,
                    br#"{"n":2}"#.to_vec(),
                    String::new(),
                    claim.clone(),
                    100,
                    Some(100),
                )
                .unwrap()
        };
        let seen_of_b = |store: &Store| {
            store
                .webxdc_state()
                .updates(test_key(), ACCOUNT, &INSTANCE, 0, 10)
                .unwrap()
                .into_iter()
                .find(|update| update.author_serial == 2)
                .unwrap()
                .seen
        };
        let (a_first, _a_temp) = open();
        append(&a_first, DEVICE, 1, r#"{"n":1}"#);
        append_b(&a_first);
        let (b_first, _b_temp) = open();
        append_b(&b_first);
        append(&b_first, DEVICE, 1, r#"{"n":1}"#);
        assert_eq!(seen_of_b(&a_first), claim);
        assert_eq!(seen_of_b(&b_first), claim);
    }

    #[test]
    fn deleting_the_instance_message_removes_its_updates_and_storage_row() {
        let (store, _temp) = open();
        append(&store, DEVICE, 1, r#"{"n":1}"#);
        store
            .webxdc_storage()
            .save(ACCOUNT, "22222222222222222222222222222222", b"sealed")
            .unwrap();
        let instance_hex = data_encoding::HEXLOWER.encode(INSTANCE.as_slice());
        store
            .webxdc_storage()
            .save(ACCOUNT, &instance_hex, b"sealed")
            .unwrap();
        assert_eq!(
            store
                .webxdc_state()
                .instance_for_message(ACCOUNT, DELIVERY)
                .unwrap(),
            Some(*INSTANCE)
        );
        assert_eq!(
            store
                .webxdc_state()
                .delete_for_message(ACCOUNT, DELIVERY)
                .unwrap(),
            Some(*INSTANCE)
        );
        assert!(
            store
                .webxdc_state()
                .instance(ACCOUNT, &INSTANCE)
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .webxdc_state()
                .updates(test_key(), ACCOUNT, &INSTANCE, 0, 10)
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .webxdc_storage()
                .load(ACCOUNT, &instance_hex)
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .webxdc_storage()
                .load(ACCOUNT, "22222222222222222222222222222222")
                .unwrap()
                .is_some(),
            "another instance keeps its row"
        );
    }

    /// Review M2: "Remove from this chat" leaves a tombstone. A re-delivered instance
    /// message (a sibling's history copy, a share copy, a repair) does not bring the app
    /// back with a reset sequence, and a later update for it is dropped instead of waiting.
    /// Deleting the instance message clears the tombstone with the conversation's rows.
    #[test]
    fn a_removed_instance_stays_removed_until_its_message_goes() {
        let (store, _temp) = open();
        let key = test_key().clone();
        append(&store, DEVICE, 1, r#"{"n":1}"#);
        assert!(
            store
                .webxdc_state()
                .remove_instance(ACCOUNT, &INSTANCE)
                .unwrap()
        );
        let write = crate::durable_write(&store.database()).unwrap();
        assert!(
            !insert_instance_in_write(&write, &key, &record()).unwrap(),
            "a re-delivered instance message does not recreate the removed app"
        );
        write.commit().unwrap();
        assert!(
            store
                .webxdc_state()
                .instance(ACCOUNT, &INSTANCE)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            append(&store, DEVICE, 2, r#"{"n":2}"#),
            WebxdcUpdateOutcome::UnknownInstance,
            "an update for a removed app is dropped, not buffered"
        );
        assert!(
            store
                .webxdc_state()
                .pending_updates(test_key(), ACCOUNT, &INSTANCE)
                .unwrap()
                .is_empty()
        );
        // The instance message itself goes: so does the tombstone.
        assert_eq!(
            store
                .webxdc_state()
                .delete_for_message(ACCOUNT, DELIVERY)
                .unwrap(),
            Some(*INSTANCE)
        );
        let write = crate::durable_write(&store.database()).unwrap();
        assert!(insert_instance_in_write(&write, &key, &record()).unwrap());
        write.commit().unwrap();
    }

    #[test]
    fn the_last_seen_serial_only_moves_forward() {
        let (store, _temp) = open();
        store
            .webxdc_state()
            .mark_seen(ACCOUNT, &INSTANCE, 5)
            .unwrap();
        store
            .webxdc_state()
            .mark_seen(ACCOUNT, &INSTANCE, 3)
            .unwrap();
        let record = store
            .webxdc_state()
            .instance(ACCOUNT, &INSTANCE)
            .unwrap()
            .unwrap();
        assert_eq!(record.last_seen_serial, 5);
    }

    #[test]
    fn authoring_an_update_appends_its_history_row_and_carrier_intent() {
        let (store, _temp) = open();
        let outcome = store
            .message_archive()
            .author_app_update(
                ACCOUNT,
                PEER,
                &INSTANCE,
                DEVICE,
                test_key(),
                br#"{"n":1}"#.to_vec(),
                "vote".to_owned(),
                Vec::new(),
                false,
                1_000,
                None,
            )
            .unwrap();
        let crate::WebxdcAuthorOutcome::Authored { update, body } = outcome else {
            panic!("the update must be authored: {outcome:?}");
        };
        assert_eq!(update.local_serial, 1);
        assert_eq!(update.author_serial, 1);
        assert_eq!(update.author_device, DEVICE);
        assert!(!body.is_empty());
        let (_, head) = store.message_archive().history_log().unwrap();
        assert_eq!(head, 1, "one APP_UPDATE row was appended");
        let page = store
            .message_archive()
            .history_page(ACCOUNT, 0, 16, 1_048_576)
            .unwrap();
        assert_eq!(page.entries.len(), 1);
        assert!(matches!(
            &page.entries[0],
            crate::MessageArchiveHistoryEntry::AppUpdate { .. }
        ));
        let intents = store
            .message_archive()
            .carrier_intents(ACCOUNT, 0, 16)
            .unwrap();
        assert_eq!(intents.len(), 1);
        assert_eq!(
            intents[0].subject.kind(),
            hub_core::dm_history::DmHistoryEntryKind::APP_UPDATE
        );
        // The next authored update takes the next author sequence.
        let crate::WebxdcAuthorOutcome::Authored { update, .. } = store
            .message_archive()
            .author_app_update(
                ACCOUNT,
                PEER,
                &INSTANCE,
                DEVICE,
                test_key(),
                br#"{"n":2}"#.to_vec(),
                String::new(),
                Vec::new(),
                false,
                1_001,
                None,
            )
            .unwrap()
        else {
            panic!("the second update must be authored");
        };
        assert_eq!(update.author_serial, 2);
    }
    /// Final audit 2026-12-10: an authored DM checkpoint releases this device's earlier rows and
    /// their DM history rows; the next update names it, and a copy of it carries the name.
    #[test]
    fn an_authored_checkpoint_releases_earlier_rows_and_their_history_rows() {
        let (store, _temp) = open();
        let author = |n: u64, checkpoint: bool| {
            let outcome = store
                .message_archive()
                .author_app_update(
                    ACCOUNT,
                    PEER,
                    &INSTANCE,
                    DEVICE,
                    test_key(),
                    format!(r#"{{"n":{n}}}"#).into_bytes(),
                    String::new(),
                    Vec::new(),
                    checkpoint,
                    1_000 + n * 60_000,
                    None,
                )
                .unwrap();
            let crate::WebxdcAuthorOutcome::Authored { update, body } = outcome else {
                panic!("update {n} must be authored: {outcome:?}");
            };
            let body = hub_core::codec::decode_canonical_body::<
                hub_core::webxdc::DirectMessageAppUpdate,
            >(&body)
            .unwrap();
            assert_eq!(body.checkpoint(), update.checkpoint);
            update
        };
        assert_eq!(author(1, false).checkpoint, 0);
        assert_eq!(author(2, false).checkpoint, 0);
        assert_eq!(history_updates(&store).len(), 2);
        let saved = author(3, true);
        assert!(saved.is_checkpoint());
        assert_eq!(author(4, false).checkpoint, 3);
        let rows = store
            .webxdc_state()
            .updates(test_key(), ACCOUNT, &INSTANCE, 0, WEBXDC_UPDATE_PAGE)
            .unwrap();
        assert_eq!(
            rows.iter().map(|row| row.author_serial).collect::<Vec<_>>(),
            [3, 4]
        );
        let copies = history_updates(&store);
        assert_eq!(copies.len(), 2, "the released rows' history rows went too");
        assert!(
            copies
                .iter()
                .all(|copy| copy.update().unwrap().checkpoint() == 3)
        );
        assert_eq!(
            store
                .webxdc_state()
                .own_share(ACCOUNT, &INSTANCE, DEVICE)
                .unwrap()
                .checkpoint,
            3
        );
    }

    /// Review H4: an app-locked start never unlocks the UI, so a DM history page that
    /// reaches an APP_UPDATE row must not need a process-wide key: the serving side opens
    /// the row with the device it holds.
    #[test]
    fn a_history_page_with_an_app_update_needs_no_ui_key() {
        let (store, _temp) = open();
        store
            .message_archive()
            .author_app_update(
                ACCOUNT,
                PEER,
                &INSTANCE,
                DEVICE,
                test_key(),
                br#"{"n":1}"#.to_vec(),
                "vote".to_owned(),
                Vec::new(),
                false,
                1_000,
                None,
            )
            .unwrap();
        let page = store
            .message_archive()
            .history_page(ACCOUNT, 0, 16, 1_048_576)
            .unwrap();
        assert_eq!(page.entries.len(), 1);
        let crate::MessageArchiveHistoryEntry::AppUpdate { update, .. } = &page.entries[0] else {
            panic!("the page names the app update");
        };
        let opened = update.open(test_device()).unwrap();
        assert_eq!(opened.author_account, ACCOUNT);
        let body = opened.update().unwrap();
        assert_eq!(body.payload.as_slice(), br#"{"n":1}"#);
        assert_eq!(body.summary.as_str(), "vote");
    }

    /// The DM history app-update entries of `store`'s log, opened.
    fn history_updates(store: &Store) -> Vec<hub_core::dm_history::DmHistoryAppUpdate> {
        store
            .message_archive()
            .history_page(ACCOUNT, 0, 64, 1_048_576)
            .unwrap()
            .entries
            .iter()
            .filter_map(|entry| match entry {
                crate::MessageArchiveHistoryEntry::AppUpdate { update, .. } => {
                    Some(update.open(test_device()).unwrap())
                }
                _ => None,
            })
            .collect()
    }

    /// CLK-A10: a friend that signs its DM updates as made in 1970, one second apart, buys no
    /// pace: no update counts as signed before its instance was created, so past the burst the
    /// rest of a fast run is paced.
    #[test]
    fn a_backdated_update_burst_is_paced() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let created_at_ms = 1_700_000_000_000;
        store
            .webxdc_state()
            .insert_instance(
                test_key(),
                &WebxdcInstance {
                    created_at_ms,
                    ..record()
                },
            )
            .unwrap();
        let burst = hub_core::webxdc_records::APP_UPDATE_PACE.burst as u64;
        let mut paced = 0;
        for serial in 1..=burst + 20 {
            let outcome = store
                .webxdc_state()
                .append_update(
                    test_key(),
                    ACCOUNT,
                    &INSTANCE,
                    PEER,
                    OTHER_DEVICE,
                    serial,
                    br#"{"n":1}"#.to_vec(),
                    String::new(),
                    Vec::new(),
                    created_at_ms + 1_000,
                    Some(1 + serial * 1_000),
                )
                .unwrap();
            if matches!(outcome, WebxdcUpdateOutcome::TooFast) {
                paced += 1;
            }
        }
        assert_eq!(paced, 20, "past the burst every update of the run is paced");
    }

    /// The peer's update `serial` as its friend packet would bring it.
    fn receive_peer(
        store: &Store,
        serial: u64,
        payload: &str,
        signed_at_ms: u64,
    ) -> WebxdcUpdateOutcome {
        store
            .webxdc_state()
            .append_update(
                test_key(),
                ACCOUNT,
                &INSTANCE,
                PEER,
                OTHER_DEVICE,
                serial,
                payload.as_bytes().to_vec(),
                String::new(),
                Vec::new(),
                signed_at_ms,
                Some(signed_at_ms),
            )
            .unwrap()
    }

    fn copied(
        author: AccountId,
        device: DeviceId,
        serial: u64,
        payload: &str,
        signed_at_ms: u64,
    ) -> hub_core::dm_history::DmHistoryAppUpdate {
        let body = hub_core::webxdc::DirectMessageAppUpdate {
            version: hub_core::wire::WireVersion::new(),
            instance: *INSTANCE,
            serial,
            payload: hub_core::bounded::BoundedBytes::new(payload.as_bytes().to_vec()).unwrap(),
            summary: hub_core::bounded::BoundedString::new(String::new()).unwrap(),
            seen: hub_core::bounded::BoundedVec::new(Vec::new()).unwrap(),
            ext: Default::default(),
        };
        hub_core::dm_history::DmHistoryAppUpdate::new(author, device, signed_at_ms, &body).unwrap()
    }

    /// Yapps lane 2 (review 5.6): an update received from the peer gets its DM history row
    /// in the write that stores it, with the peer as its author and its signed time.
    #[test]
    fn a_received_app_update_gets_a_history_row_in_its_receipts_write() {
        let (store, _temp) = open();
        assert!(matches!(
            receive_peer(&store, 1, r#"{"move":"e4"}"#, 2_000),
            WebxdcUpdateOutcome::Inserted { .. }
        ));
        let rows = history_updates(&store);
        assert_eq!(rows.len(), 1, "the received update has its history row");
        assert_eq!(rows[0].author_account, PEER);
        assert_eq!(rows[0].author_device, OTHER_DEVICE);
        assert_eq!(rows[0].signed_at_ms, 2_000);
        assert_eq!(
            rows[0].update().unwrap().payload.as_slice(),
            br#"{"move":"e4"}"#
        );
    }

    /// A later paired device gets both sides: 40 alternating updates, 20 by this account and
    /// 20 by the peer, served from one device's log and applied on a fresh one, keep their
    /// original authors.
    #[test]
    fn a_later_paired_device_gets_both_sides_of_a_dm_app() {
        let (first, _first_temp) = open();
        for n in 0..20_u64 {
            let at = 1_000 + n * 4_000;
            let crate::WebxdcAuthorOutcome::Authored { .. } = first
                .message_archive()
                .author_app_update(
                    ACCOUNT,
                    PEER,
                    &INSTANCE,
                    DEVICE,
                    test_key(),
                    format!(r#"{{"mine":{n}}}"#).into_bytes(),
                    String::new(),
                    Vec::new(),
                    false,
                    at,
                    None,
                )
                .unwrap()
            else {
                panic!("own update {n} is authored");
            };
            assert!(matches!(
                receive_peer(&first, n + 1, &format!(r#"{{"theirs":{n}}}"#), at + 2_000),
                WebxdcUpdateOutcome::Inserted { .. }
            ));
        }
        let rows = history_updates(&first);
        assert_eq!(rows.len(), 40);
        let (fresh, _fresh_temp) = open();
        for row in &rows {
            assert!(matches!(
                fresh
                    .webxdc_state()
                    .apply_copied_update(test_key(), ACCOUNT, row, 200_000)
                    .unwrap(),
                WebxdcUpdateOutcome::Inserted { .. }
            ));
        }
        let held = fresh
            .webxdc_state()
            .updates(test_key(), ACCOUNT, &INSTANCE, 0, 100)
            .unwrap();
        assert_eq!(held.len(), 40);
        assert_eq!(
            held.iter()
                .filter(|update| update.author_account == PEER)
                .count(),
            20,
            "the peer's updates keep the peer as author"
        );
        assert_eq!(
            held.iter()
                .filter(|update| update.author_account == ACCOUNT && update.author_device == DEVICE)
                .count(),
            20,
            "this account's keep their original device"
        );
        // The fresh device serves both sides on in turn.
        assert_eq!(history_updates(&fresh).len(), 40);
    }

    /// An update copied from a sibling fills the gap its successors wait behind: they apply in
    /// order in the same write, and one that waits before a copied later update is judged first.
    #[test]
    fn a_copied_predecessor_releases_the_updates_that_wait_for_it() {
        let (store, _temp) = open();
        let held = || -> Vec<u64> {
            store
                .webxdc_state()
                .updates(test_key(), ACCOUNT, &INSTANCE, 0, 100)
                .unwrap()
                .iter()
                .map(|update| update.author_serial)
                .collect()
        };
        let copy = |serial: u64| {
            store
                .webxdc_state()
                .apply_copied_update(
                    test_key(),
                    ACCOUNT,
                    &copied(
                        PEER,
                        OTHER_DEVICE,
                        serial,
                        &format!(r#"{{"n":{serial}}}"#),
                        2_000 + serial,
                    ),
                    9_000,
                )
                .unwrap()
        };
        let direct = |serial: u64| {
            receive_peer(
                &store,
                serial,
                &format!(r#"{{"n":{serial}}}"#),
                2_000 + serial,
            )
        };
        assert_eq!(direct(2), WebxdcUpdateOutcome::Pending);
        assert!(matches!(copy(1), WebxdcUpdateOutcome::Inserted { .. }));
        assert_eq!(held(), [1, 2]);
        assert!(matches!(direct(3), WebxdcUpdateOutcome::Inserted { .. }));
        // The sibling's copy jumps to 7; the author's own 5 and 6 wait here in between.
        assert_eq!(direct(5), WebxdcUpdateOutcome::Pending);
        assert_eq!(direct(6), WebxdcUpdateOutcome::Pending);
        assert_eq!(direct(8), WebxdcUpdateOutcome::Pending);
        assert!(matches!(copy(7), WebxdcUpdateOutcome::Inserted { .. }));
        assert_eq!(held(), [1, 2, 3, 5, 6, 7, 8]);
        assert_eq!(pending_rows(&store), 0);
    }

    /// The same peer update from the mailbox and from a sibling's copy is one row: copies
    /// dedupe on the original author device and sequence, whoever served them.
    #[test]
    fn the_same_update_from_the_mailbox_and_from_a_sibling_is_one_row() {
        let (store, _temp) = open();
        receive_peer(&store, 1, r#"{"a":1}"#, 2_000);
        assert_eq!(
            store
                .webxdc_state()
                .apply_copied_update(
                    test_key(),
                    ACCOUNT,
                    &copied(PEER, OTHER_DEVICE, 1, r#"{"a":1}"#, 2_000),
                    3_000,
                )
                .unwrap(),
            WebxdcUpdateOutcome::Duplicate
        );
        assert_eq!(history_updates(&store).len(), 1);
    }

    /// A copied peer update is paced on its signed time, as its packet would have been: a
    /// burst signed at once, then the next one is past the window.
    #[test]
    fn a_copied_peer_update_past_the_pace_is_refused() {
        let (store, _temp) = open();
        let burst = hub_core::webxdc_records::APP_UPDATE_PACE.burst as u64;
        for serial in 1..=burst {
            assert!(matches!(
                store
                    .webxdc_state()
                    .apply_copied_update(
                        test_key(),
                        ACCOUNT,
                        &copied(PEER, OTHER_DEVICE, serial, r#"{"a":1}"#, 2),
                        3_000,
                    )
                    .unwrap(),
                WebxdcUpdateOutcome::Inserted { .. }
            ));
        }
        assert_eq!(
            store
                .webxdc_state()
                .apply_copied_update(
                    test_key(),
                    ACCOUNT,
                    &copied(PEER, OTHER_DEVICE, burst + 1, r#"{"a":1}"#, 2),
                    3_000,
                )
                .unwrap(),
            WebxdcUpdateOutcome::TooFast
        );
        assert_eq!(history_updates(&store).len() as u64, burst);
    }

    /// A friend's checkpoint releases the friend's earlier updates and their history
    /// rows, so the log a later device or a restored backup copies starts at the checkpoint.
    /// Every row of it must land there: nothing the log still holds can come before it.
    #[test]
    fn a_copied_log_that_starts_at_a_friends_checkpoint_lands_whole() {
        const CHECKPOINT: u64 = 4;
        const LAST: u64 = CHECKPOINT + 62;
        let entry = |serial: u64| {
            let named = if serial >= CHECKPOINT { CHECKPOINT } else { 0 };
            let body = hub_core::webxdc::DirectMessageAppUpdate::encode(
                *INSTANCE,
                serial,
                format!(r#"{{"n":{serial}}}"#).as_bytes(),
                "",
                Vec::new(),
                named,
            )
            .unwrap();
            let body = hub_core::codec::decode_canonical_body(&body).unwrap();
            hub_core::dm_history::DmHistoryAppUpdate::new(PEER, OTHER_DEVICE, serial * 2_000, &body)
                .unwrap()
        };
        let (first, _first_temp) = open();
        for serial in 1..=LAST {
            assert!(matches!(
                first
                    .webxdc_state()
                    .apply_copied_update(test_key(), ACCOUNT, &entry(serial), 200_000)
                    .unwrap(),
                WebxdcUpdateOutcome::Inserted { .. }
            ));
        }
        let log = history_updates(&first);
        assert_eq!(
            log.iter()
                .map(|row| row.update().unwrap().serial)
                .collect::<Vec<_>>(),
            (CHECKPOINT..=LAST).collect::<Vec<_>>(),
            "the released updates have no history rows"
        );

        let (fresh, _fresh_temp) = open();
        let refused: Vec<_> = log
            .iter()
            .filter_map(|row| {
                let serial = row.update().unwrap().serial;
                match fresh
                    .webxdc_state()
                    .apply_copied_update(test_key(), ACCOUNT, row, 200_000)
                {
                    Ok(WebxdcUpdateOutcome::Inserted { .. }) => None,
                    other => Some(format!("{serial}: {other:?}")),
                }
            })
            .collect();
        assert!(refused.is_empty(), "updates that never landed: {refused:?}");
        assert_eq!(history_updates(&fresh).len(), log.len());
    }

    /// A copied update by a third account is not this conversation's.
    #[test]
    fn a_copied_update_by_a_third_account_is_refused() {
        let (store, _temp) = open();
        let stranger = AccountId::from_bytes([0x55; 32]);
        assert!(matches!(
            store.webxdc_state().apply_copied_update(
                test_key(),
                ACCOUNT,
                &copied(stranger, OTHER_DEVICE, 1, r#"{"a":1}"#, 2_000),
                3_000,
            ),
            Err(WebxdcStateError::AuthorNotInConversation)
        ));
    }

    /// A removed app takes no copied update.
    #[test]
    fn a_removed_app_takes_no_copied_update() {
        let (store, _temp) = open();
        assert!(
            store
                .webxdc_state()
                .remove_instance(ACCOUNT, &INSTANCE)
                .unwrap()
        );
        assert_eq!(
            store
                .webxdc_state()
                .apply_copied_update(
                    test_key(),
                    ACCOUNT,
                    &copied(PEER, OTHER_DEVICE, 1, r#"{"a":1}"#, 2_000),
                    3_000,
                )
                .unwrap(),
            WebxdcUpdateOutcome::UnknownInstance
        );
        assert!(history_updates(&store).is_empty());
    }
}
