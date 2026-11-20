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
//! sequence)`, a per-author token bucket, the next local serial in arrival
//! order, and the instance's count/byte flood bound. A duplicate is a no-op;
//! the same author sequence with another body is refused as a conflict.

use hub_core::{
    direct_message::DirectMessageAttachment,
    ids::{
        AccountId, CiphertextBlobHash, ContentId, DeliveryId, DeviceId, RoomChannelId, RoomId,
        RoomOperationId,
    },
    webxdc::{
        WEBXDC_INSTANCE_UPDATE_LIMIT, WEBXDC_MAX_SEEN, WEBXDC_MAX_SUMMARY_BYTES,
        WEBXDC_MAX_UPDATE_BYTES, WebxdcInstanceId, WebxdcSalt, WebxdcSeen, WebxdcUpdateLimit,
    },
};
use redb::{ReadableDatabase, ReadableTable};
use serde::{Deserialize, Serialize};

use crate::{Store, StoreError, schema};

const ROW_VERSION: u8 = 1;
const INSTANCE_ID_BYTES: usize = hub_core::webxdc::WEBXDC_INSTANCE_ID_BYTES;
const SEEN_ENTRY_BYTES: usize = 32 + 32 + 8;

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
        /// The pin's ledger mode: the host exposes a strict total order and
        /// refuses an app-forged `yappers` field.
        ledger: bool,
    },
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
    /// What this device knows of the bundle without holding its key: the DM
    /// body keeps the key sealed, and opening reads it from there.
    pub bundle: WebxdcBundleRef,
    /// The next author sequence this device sends for the instance.
    pub next_sequence: u64,
    /// The next local arrival serial.
    pub next_serial: u64,
    pub stored_updates: u32,
    pub stored_bytes: u64,
    pub dropped_updates: u32,
    /// The newest local serial the open app view has received.
    pub last_seen_serial: u64,
    pub created_at_ms: u64,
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

    /// Whether the instance is an app room in ledger mode.
    #[must_use]
    pub const fn is_ledger(&self) -> bool {
        matches!(self.place, WebxdcPlace::AppRoom { ledger: true, .. })
    }

    fn bytes_in_use(&self) -> usize {
        usize::try_from(self.stored_bytes).unwrap_or(usize::MAX)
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
    /// The author's per-device sequence, never 0.
    pub author_serial: u64,
    pub payload: Vec<u8>,
    pub summary: String,
    /// The causal predecessors the author claimed and this device verified.
    pub seen: Vec<WebxdcSeen>,
    pub received_at_ms: u64,
}

impl WebxdcUpdate {
    /// What the instance's flood bound counts for this row.
    #[must_use]
    pub fn stored_bytes(&self) -> usize {
        self.payload
            .len()
            .saturating_add(self.summary.len())
            .saturating_add(self.seen.len().saturating_mul(SEEN_ENTRY_BYTES))
    }

    fn validate(&self) -> Result<(), WebxdcStateError> {
        if self.local_serial == 0
            || self.author_serial == 0
            || all_zero(self.author_account.as_bytes())
            || all_zero(self.author_device.as_bytes())
            || self.payload.len() > WEBXDC_MAX_UPDATE_BYTES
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
    /// The instance's count or byte bound would be passed: the update is dropped.
    FloodLimit,
    /// The payload is not the JSON text the app update contract requires: the update is
    /// dropped and counted, so one bad row can never wedge the view.
    InvalidPayload,
    /// The instance is not here yet: the update waits for it in the bounded pending buffer.
    Pending,
    /// The instance is not here yet and its pending buffer is full: the update is dropped.
    PendingLimit,
    /// No instance of this account names that id.
    UnknownInstance,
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

fn rate_key(account: AccountId, instance: &WebxdcInstanceId, author_account: AccountId) -> Vec<u8> {
    let mut key = update_prefix(account, instance);
    key.extend_from_slice(author_account.as_bytes());
    key
}

/// How many updates one remote author may burst into one instance; the bucket then refills
/// one update a second. A single friend cannot fill the instance's update store alone.
pub const WEBXDC_AUTHOR_RATE_BURST: u32 = 60;

/// How long one author's full burst takes to refill.
pub const WEBXDC_AUTHOR_RATE_WINDOW_MS: u64 = 60_000;

/// The most updates one instance may hold from this account's own devices before its DM
/// arrives. It matches the remote author's burst, so everything the buffer holds can be applied
/// when the instance lands.
pub const WEBXDC_PENDING_UPDATES_PER_INSTANCE: usize = 60;

/// The most updates one friend may have waiting, across every instance id it names: the
/// instance id is the sender's choice, so the bound is the sender's, not the instance's.
pub const WEBXDC_PENDING_UPDATES_PER_AUTHOR: usize = 60;

/// The most bytes of sealed rows one friend may have waiting, across every instance id.
pub const WEBXDC_PENDING_BYTES_PER_AUTHOR: usize = 512 * 1024;

/// A waiting update older than this is deleted instead of applied.
pub const WEBXDC_PENDING_UPDATE_TTL_MS: u64 = 24 * 60 * 60 * 1000;

/// The bucket's one token is one update; the stored value is in thousandths.
const RATE_TOKEN_MILLI: u64 = 1_000;

/// One remote author's ledger in one instance: its token bucket, and the updates and bytes it
/// holds there, so its share of the instance bound costs one row read (review M3).
#[derive(Clone, Copy)]
struct AuthorLedger {
    updated_at_ms: u64,
    tokens_milli: u32,
    stored_updates: u32,
    stored_bytes: u64,
}

const LEDGER_BYTES: usize = 8 + 4 + 4 + 8;

fn encode_rate(ledger: AuthorLedger) -> Vec<u8> {
    let mut row = Vec::with_capacity(1 + LEDGER_BYTES);
    row.push(ROW_VERSION);
    row.extend_from_slice(&ledger.updated_at_ms.to_be_bytes());
    row.extend_from_slice(&ledger.tokens_milli.to_be_bytes());
    row.extend_from_slice(&ledger.stored_updates.to_be_bytes());
    row.extend_from_slice(&ledger.stored_bytes.to_be_bytes());
    row
}

fn decode_rate(row: &[u8]) -> Result<AuthorLedger, WebxdcStateError> {
    let corrupt = || WebxdcStateError::Corrupt("update rate row is not this version");
    let (version, encoded) = row.split_first().ok_or(corrupt())?;
    if *version != ROW_VERSION || encoded.len() != LEDGER_BYTES {
        return Err(corrupt());
    }
    Ok(AuthorLedger {
        updated_at_ms: u64::from_be_bytes(encoded[..8].try_into().map_err(|_| corrupt())?),
        tokens_milli: u32::from_be_bytes(encoded[8..12].try_into().map_err(|_| corrupt())?),
        stored_updates: u32::from_be_bytes(encoded[12..16].try_into().map_err(|_| corrupt())?),
        stored_bytes: u64::from_be_bytes(encoded[16..].try_into().map_err(|_| corrupt())?),
    })
}

/// The most of an instance's bound one remote author may hold: half of it, as a DM instance
/// has two writers, so one friend can never fill the instance alone (review M3).
fn remote_share(limit: WebxdcUpdateLimit) -> (usize, usize) {
    (limit.updates.div_ceil(2), limit.bytes.div_ceil(2))
}

/// Admit one update of `author_account` into its per-instance ledger: a token from its bucket
/// (a full burst for a new author, then one a second) and room in its share of `limit`. The
/// ledger row is written either way, so a refused update still spends its refill time; an
/// admitted one is counted in the author's share. The caller stores a refusal as a drop.
fn admit_remote_author(
    write: &redb::WriteTransaction,
    account: AccountId,
    instance: &WebxdcInstanceId,
    author_account: AccountId,
    now_ms: u64,
    update_bytes: usize,
    limit: WebxdcUpdateLimit,
) -> Result<bool, WebxdcStateError> {
    let capacity = u64::from(WEBXDC_AUTHOR_RATE_BURST) * RATE_TOKEN_MILLI;
    let key = rate_key(account, instance, author_account);
    let mut table = write.open_table(schema::WEBXDC_UPDATE_RATES)?;
    let mut ledger = match table.get(key.as_slice())? {
        Some(row) => decode_rate(row.value())?,
        None => AuthorLedger {
            updated_at_ms: now_ms,
            tokens_milli: u32::try_from(capacity)
                .map_err(|_| WebxdcStateError::Corrupt("update rate burst is too large"))?,
            stored_updates: 0,
            stored_bytes: 0,
        },
    };
    let gained = now_ms
        .saturating_sub(ledger.updated_at_ms)
        .saturating_mul(capacity)
        / WEBXDC_AUTHOR_RATE_WINDOW_MS;
    let tokens = u64::from(ledger.tokens_milli)
        .saturating_add(gained)
        .min(capacity);
    let (share_updates, share_bytes) = remote_share(limit);
    let next_bytes = ledger
        .stored_bytes
        .saturating_add(u64::try_from(update_bytes).unwrap_or(u64::MAX));
    let allowed = tokens >= RATE_TOKEN_MILLI
        && (ledger.stored_updates as usize) < share_updates
        && next_bytes <= u64::try_from(share_bytes).unwrap_or(u64::MAX);
    let tokens = if allowed {
        ledger.stored_updates = ledger.stored_updates.saturating_add(1);
        ledger.stored_bytes = next_bytes;
        tokens - RATE_TOKEN_MILLI
    } else {
        tokens
    };
    ledger.tokens_milli = u32::try_from(tokens)
        .map_err(|_| WebxdcStateError::Corrupt("update rate bucket overflowed"))?;
    ledger.updated_at_ms = now_ms;
    table.insert(key.as_slice(), encode_rate(ledger).as_slice())?;
    Ok(allowed)
}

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
    };
    if update.author_serial == 0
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
            if key.value() == row_key.as_slice() {
                existing = Some(decode_pending(
                    value.value(),
                    key_for_row,
                    account,
                    instance,
                )?);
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
    if full {
        return Ok(WebxdcUpdateOutcome::PendingLimit);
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
    for (key, value) in pending_rows_of_instance(write, record.account, peer, &record.instance)? {
        pending.push((
            key,
            decode_pending(&value, seal_key, record.account, &record.instance)?,
        ));
    }
    pending.sort_by_key(|(_, update)| {
        (
            update.received_at_ms,
            update.author_account,
            update.author_device,
            update.author_serial,
        )
    });
    {
        let mut table = write.open_table(schema::WEBXDC_PENDING_UPDATES)?;
        for (key, _) in &pending {
            table.remove(key.as_slice())?;
        }
    }
    for (_, update) in pending {
        if now_ms.saturating_sub(update.received_at_ms) > WEBXDC_PENDING_UPDATE_TTL_MS {
            continue;
        }
        match append_update_in_write(
            write,
            seal_key,
            record.account,
            &record.instance,
            update.author_account,
            update.author_device,
            update.author_serial,
            update.payload,
            update.summary,
            update.seen,
            update.received_at_ms,
            WEBXDC_INSTANCE_UPDATE_LIMIT,
        ) {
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
    row.push(ROW_VERSION);
    row.extend_from_slice(&encoded);
    Ok(row)
}

pub(crate) fn decode_instance(row: &[u8]) -> Result<WebxdcInstance, WebxdcStateError> {
    let (version, encoded) = row
        .split_first()
        .ok_or(WebxdcStateError::Corrupt("instance row is empty"))?;
    if *version != ROW_VERSION {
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
    if all_zero(&record.instance) || all_zero(&record.salt) || !place_named {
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

    /// One instance of `account`, if this device holds it.
    pub fn instance(
        &self,
        account: AccountId,
        instance: &WebxdcInstanceId,
    ) -> Result<Option<WebxdcInstance>, WebxdcStateError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::WEBXDC_INSTANCES)?;
        table
            .get(instance_key(account, instance).as_slice())?
            .map(|value| decode_instance(value.value()))
            .transpose()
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

    /// Every instance of `account`, by instance id.
    pub fn instances(&self, account: AccountId) -> Result<Vec<WebxdcInstance>, WebxdcStateError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::WEBXDC_INSTANCES)?;
        let mut instances = Vec::new();
        for entry in table.iter()? {
            let (key, value) = entry?;
            if !key.value().starts_with(account.as_bytes()) {
                continue;
            }
            instances.push(decode_instance(value.value())?);
        }
        Ok(instances)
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
        if limit == 0 || limit > WEBXDC_INSTANCE_UPDATE_LIMIT.updates {
            return Err(WebxdcStateError::InvalidLimit);
        }
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::WEBXDC_UPDATES)?;
        let prefix = update_prefix(account, instance);
        let start = update_key(account, instance, after_serial.saturating_add(1));
        let mut updates = Vec::new();
        for entry in table.range::<&[u8]>(start.as_slice()..)? {
            let (key, value) = entry?;
            if !key.value().starts_with(&prefix) {
                break;
            }
            updates.push(decode_update(value.value(), seal_key, account, instance)?);
            if updates.len() == limit {
                break;
            }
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
            if pending_key_instance(key.value()) == Some(*instance) {
                updates.push(decode_pending(value.value(), seal_key, account, instance)?);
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

    /// The newest author serial this device holds per author device of the
    /// instance, sorted by account and device: the causal set a new update
    /// from this device is authored against.
    pub fn cursors(
        &self,
        account: AccountId,
        instance: &WebxdcInstanceId,
    ) -> Result<Vec<WebxdcSeen>, WebxdcStateError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::WEBXDC_UPDATE_CURSORS)?;
        let prefix = update_prefix(account, instance);
        let mut cursors = Vec::new();
        for entry in table.range::<&[u8]>(prefix.as_slice()..)? {
            let (key, value) = entry?;
            if !key.value().starts_with(&prefix) {
                break;
            }
            let rest = &key.value()[prefix.len()..];
            if rest.len() != AccountId::BYTE_LEN + DeviceId::BYTE_LEN {
                continue;
            }
            let author_account = AccountId::from_bytes(
                rest[..AccountId::BYTE_LEN]
                    .try_into()
                    .map_err(|_| WebxdcStateError::Corrupt("update cursor account"))?,
            );
            let author_device = DeviceId::from_bytes(
                rest[AccountId::BYTE_LEN..]
                    .try_into()
                    .map_err(|_| WebxdcStateError::Corrupt("update cursor device"))?,
            );
            let serial = value
                .value()
                .try_into()
                .map_err(|_| WebxdcStateError::Corrupt("update cursor sequence"))?;
            let serial = u64::from_be_bytes(serial);
            if serial > 0 {
                cursors.push(WebxdcSeen {
                    account: author_account,
                    device: author_device,
                    serial,
                });
            }
        }
        Ok(cursors)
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
    /// pin's bundle, name and icon (an upgrade); otherwise the row is new. Returns the row now
    /// held. `record.place` must be an [`WebxdcPlace::AppRoom`].
    pub fn put_app_room_instance(
        &self,
        key: &hub_crypto::WebxdcStorageKey,
        record: &WebxdcInstance,
    ) -> Result<WebxdcInstance, WebxdcStateError> {
        let WebxdcPlace::AppRoom { lane_id, .. } = record.place else {
            return Err(WebxdcStateError::UnknownInstance);
        };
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
                held.manifest_name.clone_from(&record.manifest_name);
                held.icon_hash = record.icon_hash;
                held.bundle = record.bundle.clone();
                write.open_table(schema::WEBXDC_INSTANCES)?.insert(
                    instance_key(record.account, &record.instance).as_slice(),
                    encode_instance(&held)?.as_slice(),
                )?;
                held
            }
            None => {
                if !insert_instance_in_write(&write, key, record)? {
                    return Err(WebxdcStateError::UnknownInstance);
                }
                record.clone()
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
    /// verified the packet or lane signature that named them.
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
        limit: WebxdcUpdateLimit,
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
            received_at_ms,
            limit,
        )?;
        write.commit()?;
        Ok(outcome)
    }

    /// Webxdc S5: apply one channel lane update of a channel instance, in one write, as
    /// [`Self::append_update`] does. The caller has checked that the channel admitted it with
    /// effect and decrypted it; the author is the lane's signed author. A second apply of the
    /// same update is a duplicate.
    #[allow(clippy::too_many_arguments)]
    pub fn apply_lane_update(
        &self,
        key: &hub_crypto::WebxdcStorageKey,
        account: AccountId,
        instance: &WebxdcInstanceId,
        author_account: AccountId,
        author_device: DeviceId,
        update: &hub_core::webxdc::DirectMessageAppUpdate,
        signed_at_ms: u64,
    ) -> Result<WebxdcUpdateOutcome, WebxdcStateError> {
        let write = crate::durable_write(&self.store.database())?;
        let Some(record) = instance_in_write(&write, account, instance)? else {
            return Ok(WebxdcUpdateOutcome::UnknownInstance);
        };
        if !record.is_lane() {
            return Ok(WebxdcUpdateOutcome::UnknownInstance);
        }
        let outcome = if update.instance == *instance {
            append_update_in_write(
                &write,
                key,
                account,
                instance,
                author_account,
                author_device,
                update.serial,
                update.payload.as_slice().to_vec(),
                update.summary.as_str().to_owned(),
                update.seen.as_slice().to_vec(),
                signed_at_ms,
                WEBXDC_INSTANCE_UPDATE_LIMIT,
            )?
        } else {
            WebxdcUpdateOutcome::UnknownInstance
        };
        write.commit()?;
        Ok(outcome)
    }

    /// Webxdc S5: the next author sequence of `device` in a channel instance, taken in one
    /// write: an update signed with it and then lost is never reissued, and an instance row
    /// written again (after its message was resolved anew) never goes below what the device
    /// already wrote there, as its materialized updates show (review M2).
    pub fn take_lane_sequence(
        &self,
        account: AccountId,
        instance: &WebxdcInstanceId,
        device: DeviceId,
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

    /// Apply one update copied from this account's own device (the DM history
    /// log or the sibling mailbox carrier). The author account is the local
    /// account; the author device is the sibling that served it.
    pub fn apply_sibling_update(
        &self,
        key: &hub_crypto::WebxdcStorageKey,
        account: AccountId,
        update: &hub_core::webxdc::DirectMessageAppUpdate,
        author_device: DeviceId,
        admitted_at_ms: u64,
    ) -> Result<WebxdcUpdateOutcome, WebxdcStateError> {
        let write = crate::durable_write(&self.store.database())?;
        let outcome = append_update_in_write(
            &write,
            key,
            account,
            &update.instance,
            account,
            author_device,
            update.serial,
            update.payload.as_slice().to_vec(),
            update.summary.as_str().to_owned(),
            update.seen.as_slice().to_vec(),
            admitted_at_ms,
            WEBXDC_INSTANCE_UPDATE_LIMIT,
        )?;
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
            // An app room's instance follows the pin, never a message: removing it here
            // only drops what this device holds, and the next open builds it again.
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

/// Read one instance inside `write`.
pub(crate) fn instance_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    instance: &WebxdcInstanceId,
) -> Result<Option<WebxdcInstance>, WebxdcStateError> {
    write
        .open_table(schema::WEBXDC_INSTANCES)?
        .get(instance_key(account, instance).as_slice())?
        .map(|value| decode_instance(value.value()))
        .transpose()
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
    {
        let table = write.open_table(schema::WEBXDC_INSTANCES)?;
        if table.get(key.as_slice())?.is_some() {
            return Ok(false);
        }
    }
    if is_removed_in_write(write, record.account, &record.instance)? {
        return Ok(false);
    }
    let row = encode_instance(record)?;
    write
        .open_table(schema::WEBXDC_INSTANCES)?
        .insert(key.as_slice(), row.as_slice())?;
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
    let record = {
        let table = write.open_table(schema::WEBXDC_INSTANCES)?;
        table
            .get(key.as_slice())?
            .map(|value| decode_instance(value.value()))
            .transpose()?
    };
    let Some(record) = record else {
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
    {
        let mut cursors = write.open_table(schema::WEBXDC_UPDATE_CURSORS)?;
        let mut keys = Vec::new();
        for entry in cursors.range::<&[u8]>(prefix.as_slice()..)? {
            let (row_key, _) = entry?;
            if !row_key.value().starts_with(&prefix) {
                break;
            }
            keys.push(row_key.value().to_vec());
        }
        for row_key in keys {
            cursors.remove(row_key.as_slice())?;
        }
    }
    if let Some(peer) = record.dm_peer() {
        let rows = pending_rows_of_instance(write, account, peer, instance)?;
        let mut table = write.open_table(schema::WEBXDC_PENDING_UPDATES)?;
        for (row_key, _) in rows {
            table.remove(row_key.as_slice())?;
        }
    }
    {
        let mut table = write.open_table(schema::WEBXDC_UPDATE_RATES)?;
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
    write
        .open_table(schema::WEBXDC_INSTANCES)?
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
    Ok(true)
}

/// Apply one friend's verified update inside the receipt's own write: the live friend
/// packet and its mailbox copy both land here. The author is the packet's verified sender;
/// an update for an instance whose conversation is with another account changes nothing,
/// and an instance not here yet makes the update wait for it.
pub(crate) fn receive_friend_update_in_write(
    write: &redb::WriteTransaction,
    seal_key: &hub_crypto::WebxdcStorageKey,
    account: AccountId,
    author_account: AccountId,
    author_device: DeviceId,
    update: &hub_core::webxdc::DirectMessageAppUpdate,
    received_at_ms: u64,
) -> Result<WebxdcUpdateOutcome, WebxdcStateError> {
    if instance_in_write(write, account, &update.instance)?
        .is_some_and(|instance| instance.dm_peer() != Some(author_account))
    {
        return Ok(WebxdcUpdateOutcome::UnknownInstance);
    }
    append_update_in_write(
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
        received_at_ms,
        WEBXDC_INSTANCE_UPDATE_LIMIT,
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
    received_at_ms: u64,
    limit: WebxdcUpdateLimit,
) -> Result<WebxdcUpdateOutcome, WebxdcStateError> {
    if author_serial == 0
        || all_zero(author_account.as_bytes())
        || all_zero(author_device.as_bytes())
        || payload.len() > WEBXDC_MAX_UPDATE_BYTES
        || summary.len() > WEBXDC_MAX_SUMMARY_BYTES
        || seen.len() > WEBXDC_MAX_SEEN
    {
        return Err(WebxdcStateError::InvalidUpdate);
    }
    let key = instance_key(account, instance);
    let record = {
        let table = write.open_table(schema::WEBXDC_INSTANCES)?;
        table
            .get(key.as_slice())?
            .map(|value| decode_instance(value.value()))
            .transpose()?
    };
    let Some(mut record) = record else {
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
            },
        );
    };
    if !record.admits_author(author_account) {
        return Err(WebxdcStateError::AuthorNotInConversation);
    }
    // The app update contract carries the page's JSON text. A body that is not
    // JSON is dropped here, before any row exists, and counted: the receipt
    // stays with the packet, and no later open or delivery pass can wedge on it.
    if serde_json::from_slice::<serde_json::Value>(&payload).is_err() {
        record.dropped_updates = record.dropped_updates.saturating_add(1);
        write
            .open_table(schema::WEBXDC_INSTANCES)?
            .insert(key.as_slice(), encode_instance(&record)?.as_slice())?;
        return Ok(WebxdcUpdateOutcome::InvalidPayload);
    }
    // Only causal entries this device can verify itself are kept: a claim of an
    // update it does not hold is dropped, never shown to the app as verified.
    let seen = {
        let authors = write.open_table(schema::WEBXDC_UPDATE_AUTHORS)?;
        let mut verified = Vec::with_capacity(seen.len());
        for entry in seen {
            if verified.len() == WEBXDC_MAX_SEEN {
                break;
            }
            let key = author_key(account, instance, entry.account, entry.device, entry.serial);
            if authors.get(key.as_slice())?.is_some() {
                verified.push(entry);
            }
        }
        verified
    };
    let update = WebxdcUpdate {
        local_serial: record.next_serial,
        author_account,
        author_device,
        author_serial,
        payload,
        summary,
        seen,
        received_at_ms,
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
            let existing: [u8; 8] = existing
                .value()
                .try_into()
                .map_err(|_| WebxdcStateError::Corrupt("update author index is invalid"))?;
            let existing_serial = u64::from_be_bytes(existing);
            let updates = write.open_table(schema::WEBXDC_UPDATES)?;
            let existing_row = updates
                .get(update_key(account, instance, existing_serial).as_slice())?
                .map(|value| decode_update(value.value(), seal_key, account, instance))
                .transpose()?;
            return Ok(match existing_row {
                Some(existing)
                    if existing.payload == update.payload
                        && existing.summary == update.summary
                        && existing.seen == update.seen =>
                {
                    WebxdcUpdateOutcome::Duplicate
                }
                _ => WebxdcUpdateOutcome::Conflict,
            });
        }
    }
    // The device owner's own updates are never capped (rule 8, review M3). A
    // remote author gets a burst then one a second, and at most its share of the
    // instance bound, so one flooding friend can neither fill the instance nor
    // lock the owner out of writing to it.
    let next_bytes = record.bytes_in_use().saturating_add(update.stored_bytes());
    let remote = author_account != record.account;
    if remote
        && (record.stored_updates as usize >= limit.updates
            || next_bytes > limit.bytes
            || !admit_remote_author(
                write,
                account,
                instance,
                author_account,
                received_at_ms,
                update.stored_bytes(),
                limit,
            )?)
    {
        record.dropped_updates = record.dropped_updates.saturating_add(1);
        write
            .open_table(schema::WEBXDC_INSTANCES)?
            .insert(key.as_slice(), encode_instance(&record)?.as_slice())?;
        return Ok(WebxdcUpdateOutcome::FloodLimit);
    }
    let local_serial = record.next_serial;
    write.open_table(schema::WEBXDC_UPDATES)?.insert(
        update_key(account, instance, local_serial).as_slice(),
        row.as_slice(),
    )?;
    write
        .open_table(schema::WEBXDC_UPDATE_AUTHORS)?
        .insert(dedupe_key.as_slice(), local_serial.to_be_bytes().as_slice())?;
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
    record.next_serial = local_serial
        .checked_add(1)
        .ok_or(WebxdcStateError::Corrupt("update sequence exhausted"))?;
    record.stored_updates = record.stored_updates.saturating_add(1);
    record.stored_bytes = u64::try_from(next_bytes).unwrap_or(u64::MAX);
    write
        .open_table(schema::WEBXDC_INSTANCES)?
        .insert(key.as_slice(), encode_instance(&record)?.as_slice())?;
    Ok(WebxdcUpdateOutcome::Inserted {
        serial: local_serial,
    })
}

/// Advance one instance's `last_seen_serial`.
pub(crate) fn mark_seen_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    instance: &WebxdcInstanceId,
    serial: u64,
) -> Result<(), WebxdcStateError> {
    let key = instance_key(account, instance);
    let record = {
        let table = write.open_table(schema::WEBXDC_INSTANCES)?;
        table
            .get(key.as_slice())?
            .map(|value| decode_instance(value.value()))
            .transpose()?
    };
    let Some(mut record) = record else {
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
    const INSTANCE: WebxdcInstanceId = [0x11; 16];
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
            instance: INSTANCE,
            created_by: PEER,
            place: WebxdcPlace::Dm {
                peer: PEER,
                message_delivery_id: DELIVERY,
            },
            salt: [0x16; 32],
            manifest_name: "Shared list".to_owned(),
            icon_hash: None,
            bundle: bundle(),
            next_sequence: 1,
            next_serial: 1,
            stored_updates: 0,
            stored_bytes: 0,
            dropped_updates: 0,
            last_seen_serial: 0,
            created_at_ms: 1,
        }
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

    /// Webxdc S5: a channel instance applies a lane update once, takes author sequences above
    /// what this device already wrote there, and forgetting it drops it.
    #[test]
    fn a_channel_instance_applies_a_lane_update_once_and_never_reissues_a_sequence() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let mut channel = record();
        channel.place = WebxdcPlace::Channel {
            room_id: RoomId::from_bytes([0x21; 32]),
            channel_id: RoomChannelId::from_bytes([0x22; 32]),
            create_operation_id: RoomOperationId::from_bytes([0x23; 32]),
            bundle_origin: RoomOperationId::from_bytes([0x24; 32]),
        };
        let state = store.webxdc_state();
        assert!(state.insert_instance(test_key(), &channel).unwrap());
        let body =
            hub_core::webxdc::DirectMessageAppUpdate::encode(INSTANCE, 5, b"{}", "", Vec::new())
                .unwrap();
        let update: hub_core::webxdc::DirectMessageAppUpdate =
            hub_core::codec::decode_canonical_body(&body).unwrap();
        assert!(matches!(
            state
                .apply_lane_update(
                    test_key(),
                    ACCOUNT,
                    &INSTANCE,
                    ACCOUNT,
                    DEVICE,
                    &update,
                    1_000
                )
                .unwrap(),
            WebxdcUpdateOutcome::Inserted { .. }
        ));
        assert_eq!(
            state
                .apply_lane_update(
                    test_key(),
                    ACCOUNT,
                    &INSTANCE,
                    ACCOUNT,
                    DEVICE,
                    &update,
                    1_000
                )
                .unwrap(),
            WebxdcUpdateOutcome::Duplicate
        );
        // The row starts at 1, but the device already wrote sequence 5 here.
        assert_eq!(
            state
                .take_lane_sequence(ACCOUNT, &INSTANCE, DEVICE)
                .unwrap(),
            6
        );
        assert_eq!(
            state
                .take_lane_sequence(ACCOUNT, &INSTANCE, DEVICE)
                .unwrap(),
            7
        );
        assert!(state.forget_instance(ACCOUNT, &INSTANCE).unwrap());
        assert!(state.instance(ACCOUNT, &INSTANCE).unwrap().is_none());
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
            ledger: false,
        }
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
        assert_eq!(
            state.put_app_room_instance(test_key(), &room).unwrap(),
            room
        );
        let body =
            hub_core::webxdc::DirectMessageAppUpdate::encode(INSTANCE, 1, b"{}", "", Vec::new())
                .unwrap();
        let update: hub_core::webxdc::DirectMessageAppUpdate =
            hub_core::codec::decode_canonical_body(&body).unwrap();
        assert!(matches!(
            state
                .apply_lane_update(
                    test_key(),
                    ACCOUNT,
                    &INSTANCE,
                    ACCOUNT,
                    DEVICE,
                    &update,
                    1_000
                )
                .unwrap(),
            WebxdcUpdateOutcome::Inserted { .. }
        ));

        let mut upgrade = room.clone();
        upgrade.place = app_room_place(1, 0x42);
        upgrade.manifest_name = "Checklist 2".to_owned();
        let held = state.put_app_room_instance(test_key(), &upgrade).unwrap();
        assert_eq!(held.place, upgrade.place);
        assert_eq!(held.manifest_name, "Checklist 2");
        assert_eq!(held.stored_updates, 1);
        assert_eq!(held.next_serial, 2);
        assert_eq!(
            state
                .updates(test_key(), ACCOUNT, &INSTANCE, 0, 10)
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

    fn append(
        store: &Store,
        device: DeviceId,
        serial: u64,
        payload: &str,
        limit: WebxdcUpdateLimit,
    ) -> WebxdcUpdateOutcome {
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
                limit,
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
                hub_core::webxdc::WEBXDC_INSTANCE_UPDATE_LIMIT,
            )
            .unwrap()
    }

    #[test]
    fn update_payloads_and_summaries_are_sealed_at_rest() {
        let (store, _temp) = open();
        assert!(matches!(
            append(
                &store,
                DEVICE,
                1,
                r#"{"secret":"vote"}"#,
                hub_core::webxdc::WEBXDC_INSTANCE_UPDATE_LIMIT
            ),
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
    ) -> WebxdcUpdateOutcome {
        store
            .webxdc_state()
            .append_update(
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
                hub_core::webxdc::WEBXDC_INSTANCE_UPDATE_LIMIT,
            )
            .unwrap()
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
                append_pending(&store, instance, br#"{"n":1}"#.to_vec(), 1_000),
                WebxdcUpdateOutcome::Pending,
                "update {index} waits for its instance"
            );
        }
        assert_eq!(
            append_pending(&store, [0x61; 16], br#"{"n":1}"#.to_vec(), 1_000),
            WebxdcUpdateOutcome::PendingLimit,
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
                WebxdcUpdateOutcome::Pending => waiting += 1,
                WebxdcUpdateOutcome::PendingLimit => break,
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
            append_pending(&store, [0x63; 16], br#"{"n":1}"#.to_vec(), 1_000),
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
            append_pending(&store, [0x64; 16], br#"{"n":1}"#.to_vec(), 1_000),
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
                    hub_core::webxdc::WEBXDC_INSTANCE_UPDATE_LIMIT,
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
        assert_eq!(
            append_at(&store, PEER, DEVICE, burst + 1, 1_000),
            WebxdcUpdateOutcome::PendingLimit,
            "the friend's pending buffer is bounded"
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

    #[test]
    fn one_remote_author_cannot_burst_past_its_per_instance_rate() {
        let (store, _temp) = open();
        let burst = u64::from(crate::webxdc_state::WEBXDC_AUTHOR_RATE_BURST);
        for serial in 1..=burst {
            assert!(
                matches!(
                    append_at(&store, PEER, DEVICE, serial, 1_000),
                    WebxdcUpdateOutcome::Inserted { .. }
                ),
                "serial {serial} is inside the burst"
            );
        }
        assert_eq!(
            append_at(&store, PEER, DEVICE, burst + 1, 1_000),
            WebxdcUpdateOutcome::FloodLimit,
            "the update over the bucket is refused"
        );
        let record = store
            .webxdc_state()
            .instance(ACCOUNT, &INSTANCE)
            .unwrap()
            .unwrap();
        assert_eq!(record.dropped_updates, 1, "the drop is counted");
        // One second later the bucket has refilled one update.
        assert!(
            matches!(
                append_at(&store, PEER, DEVICE, burst + 2, 2_000),
                WebxdcUpdateOutcome::Inserted { .. }
            ),
            "the bucket refills at one update a second"
        );
    }

    fn append_limited(
        store: &Store,
        author: AccountId,
        serial: u64,
        limit: WebxdcUpdateLimit,
    ) -> WebxdcUpdateOutcome {
        store
            .webxdc_state()
            .append_update(
                test_key(),
                ACCOUNT,
                &INSTANCE,
                author,
                DEVICE,
                serial,
                br#"{"n":1}"#.to_vec(),
                String::new(),
                Vec::new(),
                1_000,
                limit,
            )
            .unwrap()
    }

    /// Review M3: a flooding friend stops at its share of the instance bound, and the
    /// device owner still writes after the friend is refused, past the bound itself.
    #[test]
    fn a_flooding_friend_takes_only_its_share_and_the_owner_still_writes() {
        let (store, _temp) = open();
        let limit = WebxdcUpdateLimit {
            updates: 4,
            bytes: 1 << 20,
        };
        for serial in 1..=2 {
            assert!(matches!(
                append_limited(&store, PEER, serial, limit),
                WebxdcUpdateOutcome::Inserted { .. }
            ));
        }
        assert_eq!(
            append_limited(&store, PEER, 3, limit),
            WebxdcUpdateOutcome::FloodLimit,
            "the friend's share is half the bound"
        );
        for serial in 1..=6 {
            assert!(
                matches!(
                    append_limited(&store, ACCOUNT, serial, limit),
                    WebxdcUpdateOutcome::Inserted { .. }
                ),
                "the owner's update {serial} is never refused"
            );
        }
        assert_eq!(
            append_limited(&store, PEER, 4, limit),
            WebxdcUpdateOutcome::FloodLimit
        );
    }

    #[test]
    fn the_local_author_is_not_rate_limited() {
        let (store, _temp) = open();
        let burst = u64::from(crate::webxdc_state::WEBXDC_AUTHOR_RATE_BURST);
        for serial in 1..=burst + 10 {
            assert!(
                matches!(
                    append_at(&store, ACCOUNT, DEVICE, serial, 1_000),
                    WebxdcUpdateOutcome::Inserted { .. }
                ),
                "the user's own update {serial} is never capped"
            );
        }
    }

    #[test]
    fn updates_keep_arrival_order_and_dedupe_by_author_and_sequence() {
        let (store, _temp) = open();
        let limit = hub_core::webxdc::WEBXDC_INSTANCE_UPDATE_LIMIT;
        assert_eq!(
            append(&store, DEVICE, 1, r#"{"n":1}"#, limit),
            WebxdcUpdateOutcome::Inserted { serial: 1 }
        );
        assert_eq!(
            append(&store, DEVICE, 2, r#"{"n":2}"#, limit),
            WebxdcUpdateOutcome::Inserted { serial: 2 }
        );
        // The same author sequence with the same body is a no-op.
        assert_eq!(
            append(&store, DEVICE, 2, r#"{"n":2}"#, limit),
            WebxdcUpdateOutcome::Duplicate
        );
        // The same author sequence with another body is a fork.
        assert_eq!(
            append(&store, DEVICE, 2, r#"{"n":9}"#, limit),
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
        assert_eq!(record.stored_updates, 2);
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
            hub_core::webxdc::WEBXDC_INSTANCE_UPDATE_LIMIT,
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
    fn the_count_bound_drops_the_next_update_and_counts_it() {
        let (store, _temp) = open();
        let limit = WebxdcUpdateLimit {
            updates: 1,
            bytes: 1024,
        };
        assert_eq!(
            append(&store, DEVICE, 1, r#"{"n":1}"#, limit),
            WebxdcUpdateOutcome::Inserted { serial: 1 }
        );
        assert_eq!(
            append(&store, DEVICE, 2, r#"{"n":2}"#, limit),
            WebxdcUpdateOutcome::FloodLimit
        );
        let record = store
            .webxdc_state()
            .instance(ACCOUNT, &INSTANCE)
            .unwrap()
            .unwrap();
        assert_eq!(record.stored_updates, 1);
        assert_eq!(record.dropped_updates, 1);
        assert_eq!(
            store
                .webxdc_state()
                .updates(test_key(), ACCOUNT, &INSTANCE, 0, 10)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn the_byte_bound_drops_the_next_update() {
        let (store, _temp) = open();
        let limit = WebxdcUpdateLimit {
            updates: 100,
            bytes: 8,
        };
        assert_eq!(
            append(&store, DEVICE, 1, r#"{"n":1}"#, limit),
            WebxdcUpdateOutcome::FloodLimit
        );
        let record = store
            .webxdc_state()
            .instance(ACCOUNT, &INSTANCE)
            .unwrap()
            .unwrap();
        assert_eq!(record.stored_updates, 0);
        assert_eq!(record.dropped_updates, 1);
    }

    #[test]
    fn cursors_keep_the_newest_sequence_per_author_device() {
        let (store, _temp) = open();
        let limit = hub_core::webxdc::WEBXDC_INSTANCE_UPDATE_LIMIT;
        append(&store, DEVICE, 4, r#"{"n":1}"#, limit);
        append(&store, DEVICE, 2, r#"{"n":2}"#, limit);
        append(&store, OTHER_DEVICE, 7, r#"{"n":3}"#, limit);
        let mut cursors = store.webxdc_state().cursors(ACCOUNT, &INSTANCE).unwrap();
        cursors.sort_by_key(|entry| entry.device);
        assert_eq!(
            cursors,
            vec![
                WebxdcSeen {
                    account: PEER,
                    device: DEVICE,
                    serial: 4,
                },
                WebxdcSeen {
                    account: PEER,
                    device: OTHER_DEVICE,
                    serial: 7,
                },
            ]
        );
    }

    #[test]
    fn unseen_causal_claims_are_dropped_and_held_ones_kept() {
        let (store, _temp) = open();
        let limit = hub_core::webxdc::WEBXDC_INSTANCE_UPDATE_LIMIT;
        append(&store, DEVICE, 1, r#"{"n":1}"#, limit);
        let outcome = store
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
                vec![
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
                ],
                100,
                limit,
            )
            .unwrap();
        assert_eq!(outcome, WebxdcUpdateOutcome::Inserted { serial: 2 });
        let update = store
            .webxdc_state()
            .updates(test_key(), ACCOUNT, &INSTANCE, 1, 1)
            .unwrap()
            .pop()
            .unwrap();
        assert_eq!(
            update.seen,
            vec![WebxdcSeen {
                account: PEER,
                device: DEVICE,
                serial: 1,
            }]
        );
    }

    #[test]
    fn deleting_the_instance_message_removes_its_updates_and_storage_row() {
        let (store, _temp) = open();
        let limit = hub_core::webxdc::WEBXDC_INSTANCE_UPDATE_LIMIT;
        append(&store, DEVICE, 1, r#"{"n":1}"#, limit);
        store
            .webxdc_storage()
            .save(ACCOUNT, "22222222222222222222222222222222", b"sealed")
            .unwrap();
        let instance_hex = data_encoding::HEXLOWER.encode(&INSTANCE);
        store
            .webxdc_storage()
            .save(ACCOUNT, &instance_hex, b"sealed")
            .unwrap();
        assert_eq!(
            store
                .webxdc_state()
                .instance_for_message(ACCOUNT, DELIVERY)
                .unwrap(),
            Some(INSTANCE)
        );
        assert_eq!(
            store
                .webxdc_state()
                .delete_for_message(ACCOUNT, DELIVERY)
                .unwrap(),
            Some(INSTANCE)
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
        let limit = hub_core::webxdc::WEBXDC_INSTANCE_UPDATE_LIMIT;
        append(&store, DEVICE, 1, r#"{"n":1}"#, limit);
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
            append(&store, DEVICE, 2, r#"{"n":2}"#, limit),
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
            Some(INSTANCE)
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
                1_000,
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
                1_001,
            )
            .unwrap()
        else {
            panic!("the second update must be authored");
        };
        assert_eq!(update.author_serial, 2);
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
                1_000,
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
        assert_eq!(opened.payload.as_slice(), br#"{"n":1}"#);
        assert_eq!(opened.summary.as_str(), "vote");
    }
}
