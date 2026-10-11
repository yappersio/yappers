//! Messages this device's user sent that are not committed yet (FE-02, schema
//! 125): each a send intent the app sealed to this device's own key, kept from
//! the moment the user pressed send until the message itself commits, so a
//! quit or a crash loses nothing. Nothing here is signed or synced: a row is
//! bound to its owner -- the account, the device and the device's generation
//! -- by its key, and only that device can open its seal, as the outbox's
//! sealed payload sources are.
//!
//! A row is identified by its send request id, which the send that commits the
//! message names: that commit removes the row and records the request's
//! receipt in its own write transaction ([`complete_pending_send_in_write`]),
//! so a crash leaves either the row or the message, never both and never
//! neither. A send naming a request that already has a receipt commits
//! nothing and answers with the receipt instead, so no request ever commits a
//! second message. Receipts are kept for the newest
//! [`MAX_SEND_RECEIPTS_PER_OWNER`] requests of each owner, long enough for a
//! retry of an answer the app did not receive.
//!
//! Rows keep the order they were written in (`seq`), and whether the last try
//! failed and why, so the app shows them after a restart exactly as before.

use hub_core::ids::{
    AccountId, DeliveryId, DeviceId, PacketId, RoomChannelId, RoomId, RoomMessageId,
    RoomOperationId,
};
use redb::{ReadableDatabase, ReadableTable};

use crate::{Store, StoreError, schema};

/// The most unsent messages one owner keeps.
pub const MAX_PENDING_SENDS_PER_OWNER: usize = 256;
/// The most bytes one sealed send intent may take.
pub const MAX_PENDING_SEND_SEALED_BYTES: usize = 68 * 1024;
/// The most receipts of committed requests one owner keeps.
pub const MAX_SEND_RECEIPTS_PER_OWNER: usize = 256;
/// The longest error code a failed row keeps.
pub const MAX_PENDING_SEND_ERROR_CODE_BYTES: usize = 64;

const OWNER_BYTES: usize = AccountId::BYTE_LEN + DeviceId::BYTE_LEN + 4;
const SEQ_KEY_BYTES: usize = OWNER_BYTES + 8;
const REQUEST_KEY_BYTES: usize = OWNER_BYTES + SendRequestId::BYTE_LEN;
const ROW_VERSION: u8 = 1;
const INDEX_PENDING: u8 = 0;
const INDEX_RECEIPT: u8 = 1;
const RECEIPT_SPACE: u8 = 1;
const RECEIPT_DIRECT: u8 = 2;

/// Whose unsent messages these are: one generation of one device of one account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PendingSendOwner {
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
}

/// The app's id for one send: random, chosen when the user pressed send.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SendRequestId([u8; 16]);

impl SendRequestId {
    pub const BYTE_LEN: usize = 16;

    #[must_use]
    pub const fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

/// One owner's request, as the commit that completes it names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PendingSendRequest {
    pub owner: PendingSendOwner,
    pub request_id: SendRequestId,
}

/// Whether a row waits to be sent or its last try failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingSendState {
    Queued,
    Failed,
}

/// One unsent message, as kept.
#[derive(Clone, PartialEq, Eq)]
pub struct PendingSendRow {
    pub request_id: SendRequestId,
    pub state: PendingSendState,
    /// Why the last try failed, for a failed row.
    pub error_code: Option<String>,
    pub created_at_ms: u64,
    /// The send intent, sealed to the owner device's own key.
    pub sealed: Vec<u8>,
}

impl std::fmt::Debug for PendingSendRow {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PendingSendRow")
            .field("request_id", &self.request_id)
            .field("state", &self.state)
            .field("error_code", &self.error_code)
            .field("created_at_ms", &self.created_at_ms)
            .field("sealed_bytes", &self.sealed.len())
            .finish()
    }
}

/// What the commit of one request wrote: the message's identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendReceipt {
    Space {
        room_id: RoomId,
        channel_id: RoomChannelId,
        message_id: RoomMessageId,
        operation_id: RoomOperationId,
    },
    Direct {
        peer_account_id: AccountId,
        delivery_id: DeliveryId,
        packet_id: PacketId,
    },
}

/// What [`Store::put_pending_send`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingSendPut {
    Added,
    /// The request is kept already; nothing changed.
    AlreadyPending,
    /// The request committed already; nothing changed.
    AlreadySent(SendReceipt),
}

impl Store {
    /// Keeps the sealed send intent of `request_id` after the owner's other
    /// unsent messages. A request kept or committed already changes nothing.
    pub fn put_pending_send(
        &self,
        owner: PendingSendOwner,
        request_id: SendRequestId,
        created_at_ms: u64,
        sealed: &[u8],
    ) -> Result<PendingSendPut, PendingSendError> {
        validate_owner(owner)?;
        validate_request(request_id)?;
        if sealed.is_empty() || sealed.len() > MAX_PENDING_SEND_SEALED_BYTES {
            return Err(PendingSendError::Invalid("sealed send intent size"));
        }
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        let outcome = {
            let mut rows = write
                .open_table(schema::PENDING_SENDS)
                .map_err(StoreError::from)?;
            let mut requests = write
                .open_table(schema::PENDING_SEND_REQUESTS)
                .map_err(StoreError::from)?;
            let receipts = write
                .open_table(schema::PENDING_SEND_RECEIPTS)
                .map_err(StoreError::from)?;
            let request_key = request_key(owner, request_id);
            let existing = requests
                .get(request_key.as_slice())
                .map_err(StoreError::from)?
                .map(|value| decode_index(value.value()))
                .transpose()?;
            match existing {
                Some(Index::Pending(_)) => PendingSendPut::AlreadyPending,
                Some(Index::Receipt(seq)) => {
                    PendingSendPut::AlreadySent(read_receipt(&receipts, owner, seq, request_id)?)
                }
                None => {
                    let (count, last) = owner_rows(&rows, owner)?;
                    if count >= MAX_PENDING_SENDS_PER_OWNER {
                        return Err(PendingSendError::QuotaExceeded);
                    }
                    let seq = next_seq(last)?;
                    let row = PendingSendRow {
                        request_id,
                        state: PendingSendState::Queued,
                        error_code: None,
                        created_at_ms,
                        sealed: sealed.to_vec(),
                    };
                    rows.insert(seq_key(owner, seq).as_slice(), encode_row(&row).as_slice())
                        .map_err(StoreError::from)?;
                    requests
                        .insert(
                            request_key.as_slice(),
                            encode_index(Index::Pending(seq)).as_slice(),
                        )
                        .map_err(StoreError::from)?;
                    PendingSendPut::Added
                }
            }
        };
        if outcome == PendingSendPut::Added {
            write.commit().map_err(StoreError::from)?;
        } else {
            write.abort().map_err(StoreError::from)?;
        }
        Ok(outcome)
    }

    /// The owner's unsent messages, in the order they were written.
    pub fn pending_sends(
        &self,
        owner: PendingSendOwner,
    ) -> Result<Vec<PendingSendRow>, PendingSendError> {
        validate_owner(owner)?;
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let rows = read
            .open_table(schema::PENDING_SENDS)
            .map_err(StoreError::from)?;
        let (start, end) = seq_range(owner);
        let mut kept = Vec::new();
        for entry in rows
            .range(start.as_slice()..=end.as_slice())
            .map_err(StoreError::from)?
        {
            let (_, value) = entry.map_err(StoreError::from)?;
            kept.push(decode_row(value.value())?);
        }
        Ok(kept)
    }

    /// Records whether the owner's unsent `request_id` waits or failed, and
    /// why: whether the request is kept.
    pub fn mark_pending_send(
        &self,
        owner: PendingSendOwner,
        request_id: SendRequestId,
        state: PendingSendState,
        error_code: Option<&str>,
    ) -> Result<bool, PendingSendError> {
        validate_owner(owner)?;
        validate_request(request_id)?;
        let error_code = match (state, error_code) {
            (PendingSendState::Queued, _) => None,
            (PendingSendState::Failed, Some(code)) => Some(validate_error_code(code)?),
            (PendingSendState::Failed, None) => None,
        };
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        let marked = {
            let mut rows = write
                .open_table(schema::PENDING_SENDS)
                .map_err(StoreError::from)?;
            let requests = write
                .open_table(schema::PENDING_SEND_REQUESTS)
                .map_err(StoreError::from)?;
            let index = requests
                .get(request_key(owner, request_id).as_slice())
                .map_err(StoreError::from)?
                .map(|value| decode_index(value.value()))
                .transpose()?;
            match index {
                Some(Index::Pending(seq)) => {
                    let key = seq_key(owner, seq);
                    let mut row = rows
                        .get(key.as_slice())
                        .map_err(StoreError::from)?
                        .map(|value| decode_row(value.value()))
                        .transpose()?
                        .ok_or(PendingSendError::Corrupt("pending send index names no row"))?;
                    row.state = state;
                    row.error_code = error_code;
                    rows.insert(key.as_slice(), encode_row(&row).as_slice())
                        .map_err(StoreError::from)?;
                    true
                }
                Some(Index::Receipt(_)) | None => false,
            }
        };
        write.commit().map_err(StoreError::from)?;
        Ok(marked)
    }

    /// Drops the owner's unsent `request_id`, which the user discarded:
    /// whether it was kept.
    pub fn discard_pending_send(
        &self,
        owner: PendingSendOwner,
        request_id: SendRequestId,
    ) -> Result<bool, PendingSendError> {
        validate_owner(owner)?;
        validate_request(request_id)?;
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        let removed = {
            let mut rows = write
                .open_table(schema::PENDING_SENDS)
                .map_err(StoreError::from)?;
            let mut requests = write
                .open_table(schema::PENDING_SEND_REQUESTS)
                .map_err(StoreError::from)?;
            let request_key = request_key(owner, request_id);
            let index = requests
                .get(request_key.as_slice())
                .map_err(StoreError::from)?
                .map(|value| decode_index(value.value()))
                .transpose()?;
            match index {
                Some(Index::Pending(seq)) => {
                    rows.remove(seq_key(owner, seq).as_slice())
                        .map_err(StoreError::from)?;
                    requests
                        .remove(request_key.as_slice())
                        .map_err(StoreError::from)?;
                    true
                }
                Some(Index::Receipt(_)) | None => false,
            }
        };
        write.commit().map_err(StoreError::from)?;
        Ok(removed)
    }

    /// The receipt of the owner's `request_id`, once a commit completed it.
    pub fn send_receipt(
        &self,
        owner: PendingSendOwner,
        request_id: SendRequestId,
    ) -> Result<Option<SendReceipt>, PendingSendError> {
        validate_owner(owner)?;
        validate_request(request_id)?;
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let requests = read
            .open_table(schema::PENDING_SEND_REQUESTS)
            .map_err(StoreError::from)?;
        let receipts = read
            .open_table(schema::PENDING_SEND_RECEIPTS)
            .map_err(StoreError::from)?;
        let index = requests
            .get(request_key(owner, request_id).as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_index(value.value()))
            .transpose()?;
        match index {
            Some(Index::Receipt(seq)) => Ok(Some(read_receipt(&receipts, owner, seq, request_id)?)),
            Some(Index::Pending(_)) | None => Ok(None),
        }
    }

    /// Drops every unsent message, request and receipt the owner's account
    /// keeps under a device or device generation other than the owner's: each
    /// was sealed to keys this device no longer holds, so it can never be
    /// opened or sent again. Another account's rows stay. Returns how many
    /// rows went; each owner held at most its bounds of them.
    pub fn drop_pending_sends_of_other_devices(
        &self,
        owner: PendingSendOwner,
    ) -> Result<usize, PendingSendError> {
        validate_owner(owner)?;
        let current = owner_prefix(owner);
        let account = owner.account_id.as_bytes();
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        let mut dropped = 0_usize;
        for definition in [
            schema::PENDING_SENDS,
            schema::PENDING_SEND_REQUESTS,
            schema::PENDING_SEND_RECEIPTS,
        ] {
            let mut table = write.open_table(definition).map_err(StoreError::from)?;
            let mut stale = Vec::new();
            for entry in table
                .range(account.as_slice()..)
                .map_err(StoreError::from)?
            {
                let (key, _) = entry.map_err(StoreError::from)?;
                let key = key.value();
                if !key.starts_with(account) {
                    break;
                }
                if key.get(..OWNER_BYTES) != Some(current.as_slice()) {
                    stale.push(key.to_vec());
                }
            }
            for key in &stale {
                table.remove(key.as_slice()).map_err(StoreError::from)?;
            }
            dropped += stale.len();
        }
        if dropped == 0 {
            write.abort().map_err(StoreError::from)?;
        } else {
            write.commit().map_err(StoreError::from)?;
        }
        Ok(dropped)
    }
}

/// Completes `request` in the write transaction that commits its message:
/// drops its unsent row, when there is one, and keeps `receipt` as its answer.
/// Refused with [`PendingSendError::AlreadySent`] when the request committed
/// already, which the caller turns into that answer after dropping its write.
pub(crate) fn complete_pending_send_in_write(
    write: &redb::WriteTransaction,
    request: PendingSendRequest,
    receipt: SendReceipt,
) -> Result<(), PendingSendError> {
    let PendingSendRequest { owner, request_id } = request;
    validate_owner(owner)?;
    validate_request(request_id)?;
    let mut rows = write
        .open_table(schema::PENDING_SENDS)
        .map_err(StoreError::from)?;
    let mut requests = write
        .open_table(schema::PENDING_SEND_REQUESTS)
        .map_err(StoreError::from)?;
    let mut receipts = write
        .open_table(schema::PENDING_SEND_RECEIPTS)
        .map_err(StoreError::from)?;
    let request_key = request_key(owner, request_id);
    let index = requests
        .get(request_key.as_slice())
        .map_err(StoreError::from)?
        .map(|value| decode_index(value.value()))
        .transpose()?;
    match index {
        Some(Index::Receipt(seq)) => {
            return Err(PendingSendError::AlreadySent(read_receipt(
                &receipts, owner, seq, request_id,
            )?));
        }
        Some(Index::Pending(seq)) => {
            rows.remove(seq_key(owner, seq).as_slice())
                .map_err(StoreError::from)?;
        }
        None => {}
    }
    let (count, last) = owner_rows(&receipts, owner)?;
    let seq = next_seq(last)?;
    receipts
        .insert(
            seq_key(owner, seq).as_slice(),
            encode_receipt(request_id, receipt).as_slice(),
        )
        .map_err(StoreError::from)?;
    requests
        .insert(
            request_key.as_slice(),
            encode_index(Index::Receipt(seq)).as_slice(),
        )
        .map_err(StoreError::from)?;
    // The oldest receipts go past the bound, and their requests with them.
    let mut excess = (count + 1).saturating_sub(MAX_SEND_RECEIPTS_PER_OWNER);
    while excess > 0 {
        let (start, end) = seq_range(owner);
        let oldest = receipts
            .range(start.as_slice()..=end.as_slice())
            .map_err(StoreError::from)?
            .next()
            .transpose()
            .map_err(StoreError::from)?
            .map(|(key, value)| (key.value().to_vec(), value.value().to_vec()));
        let Some((key, value)) = oldest else {
            break;
        };
        let (old_request, _) = decode_receipt(&value)?;
        receipts.remove(key.as_slice()).map_err(StoreError::from)?;
        requests
            .remove(self::request_key(owner, old_request).as_slice())
            .map_err(StoreError::from)?;
        excess -= 1;
    }
    Ok(())
}

/// Every row decodes, every owner stays within its bounds, and every unsent
/// row's request names it.
pub(crate) fn audit(database: &redb::Database) -> Result<(), StoreError> {
    let read = database.begin_read()?;
    let rows = read.open_table(schema::PENDING_SENDS)?;
    let requests = read.open_table(schema::PENDING_SEND_REQUESTS)?;
    let receipts = read.open_table(schema::PENDING_SEND_RECEIPTS)?;
    let corrupt = |_: PendingSendError| StoreError::Corrupt("pending send row is invalid");
    let mut owners = std::collections::BTreeMap::<Vec<u8>, usize>::new();
    for entry in rows.iter()? {
        let (key, value) = entry?;
        let key = key.value();
        if key.len() != SEQ_KEY_BYTES {
            return Err(StoreError::Corrupt("pending send key is invalid"));
        }
        let row = decode_row(value.value()).map_err(corrupt)?;
        let owner = &key[..OWNER_BYTES];
        let count = owners.entry(owner.to_vec()).or_default();
        *count += 1;
        if *count > MAX_PENDING_SENDS_PER_OWNER {
            return Err(StoreError::Corrupt("pending sends exceed their bound"));
        }
        let mut request_key = owner.to_vec();
        request_key.extend_from_slice(row.request_id.as_bytes());
        let index = requests
            .get(request_key.as_slice())?
            .map(|value| decode_index(value.value()))
            .transpose()
            .map_err(corrupt)?;
        let seq = u64::from_be_bytes(key[OWNER_BYTES..].try_into().unwrap_or_default());
        if index != Some(Index::Pending(seq)) {
            return Err(StoreError::Corrupt("pending send row has no request"));
        }
    }
    for entry in requests.iter()? {
        let (key, value) = entry?;
        if key.value().len() != REQUEST_KEY_BYTES {
            return Err(StoreError::Corrupt("pending send request key is invalid"));
        }
        decode_index(value.value()).map_err(corrupt)?;
    }
    let mut receipt_owners = std::collections::BTreeMap::<Vec<u8>, usize>::new();
    for entry in receipts.iter()? {
        let (key, value) = entry?;
        if key.value().len() != SEQ_KEY_BYTES {
            return Err(StoreError::Corrupt("send receipt key is invalid"));
        }
        decode_receipt(value.value()).map_err(corrupt)?;
        let count = receipt_owners
            .entry(key.value()[..OWNER_BYTES].to_vec())
            .or_default();
        *count += 1;
        if *count > MAX_SEND_RECEIPTS_PER_OWNER {
            return Err(StoreError::Corrupt("send receipts exceed their bound"));
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Index {
    Pending(u64),
    Receipt(u64),
}

fn validate_owner(owner: PendingSendOwner) -> Result<(), PendingSendError> {
    if owner.account_id.as_bytes() == &[0; 32]
        || owner.device_id.as_bytes() == &[0; 32]
        || owner.device_generation == 0
    {
        return Err(PendingSendError::Invalid("pending send owner"));
    }
    Ok(())
}

fn validate_request(request_id: SendRequestId) -> Result<(), PendingSendError> {
    if request_id.as_bytes() == &[0; 16] {
        return Err(PendingSendError::Invalid("send request id"));
    }
    Ok(())
}

fn validate_error_code(code: &str) -> Result<String, PendingSendError> {
    if code.is_empty()
        || code.len() > MAX_PENDING_SEND_ERROR_CODE_BYTES
        || !code
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
    {
        return Err(PendingSendError::Invalid("pending send error code"));
    }
    Ok(code.to_owned())
}

fn owner_prefix(owner: PendingSendOwner) -> [u8; OWNER_BYTES] {
    let mut prefix = [0_u8; OWNER_BYTES];
    prefix[..32].copy_from_slice(owner.account_id.as_bytes());
    prefix[32..64].copy_from_slice(owner.device_id.as_bytes());
    prefix[64..].copy_from_slice(&owner.device_generation.to_be_bytes());
    prefix
}

fn seq_key(owner: PendingSendOwner, seq: u64) -> [u8; SEQ_KEY_BYTES] {
    let mut key = [0_u8; SEQ_KEY_BYTES];
    key[..OWNER_BYTES].copy_from_slice(&owner_prefix(owner));
    key[OWNER_BYTES..].copy_from_slice(&seq.to_be_bytes());
    key
}

/// Inclusive bounds covering exactly the owner's rows of a seq-keyed table.
fn seq_range(owner: PendingSendOwner) -> ([u8; SEQ_KEY_BYTES], [u8; SEQ_KEY_BYTES]) {
    (seq_key(owner, 0), seq_key(owner, u64::MAX))
}

fn request_key(owner: PendingSendOwner, request_id: SendRequestId) -> [u8; REQUEST_KEY_BYTES] {
    let mut key = [0_u8; REQUEST_KEY_BYTES];
    key[..OWNER_BYTES].copy_from_slice(&owner_prefix(owner));
    key[OWNER_BYTES..].copy_from_slice(request_id.as_bytes());
    key
}

/// How many rows the owner holds in a seq-keyed table, and the last one's seq.
fn owner_rows(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    owner: PendingSendOwner,
) -> Result<(usize, Option<u64>), PendingSendError> {
    let (start, end) = seq_range(owner);
    let mut count = 0_usize;
    let mut last = None;
    for entry in table
        .range(start.as_slice()..=end.as_slice())
        .map_err(StoreError::from)?
    {
        let (key, _) = entry.map_err(StoreError::from)?;
        count += 1;
        last = Some(seq_of(key.value())?);
    }
    Ok((count, last))
}

fn seq_of(key: &[u8]) -> Result<u64, PendingSendError> {
    key.get(OWNER_BYTES..)
        .and_then(|bytes| bytes.try_into().ok())
        .map(u64::from_be_bytes)
        .ok_or(PendingSendError::Corrupt("pending send key"))
}

fn next_seq(last: Option<u64>) -> Result<u64, PendingSendError> {
    match last {
        None => Ok(1),
        Some(seq) => seq
            .checked_add(1)
            .ok_or(PendingSendError::Corrupt("pending send order is exhausted")),
    }
}

fn encode_index(index: Index) -> [u8; 9] {
    let (tag, seq) = match index {
        Index::Pending(seq) => (INDEX_PENDING, seq),
        Index::Receipt(seq) => (INDEX_RECEIPT, seq),
    };
    let mut value = [0_u8; 9];
    value[0] = tag;
    value[1..].copy_from_slice(&seq.to_be_bytes());
    value
}

fn decode_index(value: &[u8]) -> Result<Index, PendingSendError> {
    let corrupt = || PendingSendError::Corrupt("pending send request index");
    let (tag, seq) = value.split_first().ok_or_else(corrupt)?;
    let seq = u64::from_be_bytes(seq.try_into().map_err(|_| corrupt())?);
    match *tag {
        INDEX_PENDING => Ok(Index::Pending(seq)),
        INDEX_RECEIPT => Ok(Index::Receipt(seq)),
        _ => Err(corrupt()),
    }
}

fn encode_row(row: &PendingSendRow) -> Vec<u8> {
    let error = row.error_code.as_deref().unwrap_or_default().as_bytes();
    let mut value = Vec::with_capacity(1 + 16 + 1 + 8 + 1 + error.len() + row.sealed.len());
    value.push(ROW_VERSION);
    value.extend_from_slice(row.request_id.as_bytes());
    value.push(match row.state {
        PendingSendState::Queued => 0,
        PendingSendState::Failed => 1,
    });
    value.extend_from_slice(&row.created_at_ms.to_be_bytes());
    value.push(u8::try_from(error.len()).unwrap_or(0));
    value.extend_from_slice(error);
    value.extend_from_slice(&row.sealed);
    value
}

fn decode_row(value: &[u8]) -> Result<PendingSendRow, PendingSendError> {
    let corrupt = || PendingSendError::Corrupt("pending send row");
    let mut reader = Reader(value);
    if reader.array::<1>().ok_or_else(corrupt)? != [ROW_VERSION] {
        return Err(corrupt());
    }
    let request_id = SendRequestId::from_bytes(reader.array().ok_or_else(corrupt)?);
    validate_request(request_id).map_err(|_| corrupt())?;
    let state = match reader.array::<1>().ok_or_else(corrupt)? {
        [0] => PendingSendState::Queued,
        [1] => PendingSendState::Failed,
        _ => return Err(corrupt()),
    };
    let created_at_ms = u64::from_be_bytes(reader.array().ok_or_else(corrupt)?);
    let [error_len] = reader.array::<1>().ok_or_else(corrupt)?;
    let error = reader.take(usize::from(error_len)).ok_or_else(corrupt)?;
    let error_code = if error.is_empty() {
        None
    } else {
        let code = std::str::from_utf8(error).map_err(|_| corrupt())?;
        Some(validate_error_code(code).map_err(|_| corrupt())?)
    };
    if state == PendingSendState::Queued && error_code.is_some() {
        return Err(corrupt());
    }
    let sealed = reader.0.to_vec();
    if sealed.is_empty() || sealed.len() > MAX_PENDING_SEND_SEALED_BYTES {
        return Err(corrupt());
    }
    Ok(PendingSendRow {
        request_id,
        state,
        error_code,
        created_at_ms,
        sealed,
    })
}

fn encode_receipt(request_id: SendRequestId, receipt: SendReceipt) -> Vec<u8> {
    let mut value = Vec::with_capacity(16 + 1 + 128);
    value.extend_from_slice(request_id.as_bytes());
    match receipt {
        SendReceipt::Space {
            room_id,
            channel_id,
            message_id,
            operation_id,
        } => {
            value.push(RECEIPT_SPACE);
            value.extend_from_slice(room_id.as_bytes());
            value.extend_from_slice(channel_id.as_bytes());
            value.extend_from_slice(message_id.as_bytes());
            value.extend_from_slice(operation_id.as_bytes());
        }
        SendReceipt::Direct {
            peer_account_id,
            delivery_id,
            packet_id,
        } => {
            value.push(RECEIPT_DIRECT);
            value.extend_from_slice(peer_account_id.as_bytes());
            value.extend_from_slice(delivery_id.as_bytes());
            value.extend_from_slice(packet_id.as_bytes());
        }
    }
    value
}

fn decode_receipt(value: &[u8]) -> Result<(SendRequestId, SendReceipt), PendingSendError> {
    let corrupt = || PendingSendError::Corrupt("send receipt");
    let mut reader = Reader(value);
    let request_id = SendRequestId::from_bytes(reader.array().ok_or_else(corrupt)?);
    let receipt = match reader.array::<1>().ok_or_else(corrupt)? {
        [RECEIPT_SPACE] => SendReceipt::Space {
            room_id: RoomId::from_bytes(reader.array().ok_or_else(corrupt)?),
            channel_id: RoomChannelId::from_bytes(reader.array().ok_or_else(corrupt)?),
            message_id: RoomMessageId::from_bytes(reader.array().ok_or_else(corrupt)?),
            operation_id: RoomOperationId::from_bytes(reader.array().ok_or_else(corrupt)?),
        },
        [RECEIPT_DIRECT] => SendReceipt::Direct {
            peer_account_id: AccountId::from_bytes(reader.array().ok_or_else(corrupt)?),
            delivery_id: DeliveryId::from_bytes(reader.array().ok_or_else(corrupt)?),
            packet_id: PacketId::from_bytes(reader.array().ok_or_else(corrupt)?),
        },
        _ => return Err(corrupt()),
    };
    if !reader.0.is_empty() {
        return Err(corrupt());
    }
    Ok((request_id, receipt))
}

fn read_receipt(
    receipts: &impl ReadableTable<&'static [u8], &'static [u8]>,
    owner: PendingSendOwner,
    seq: u64,
    request_id: SendRequestId,
) -> Result<SendReceipt, PendingSendError> {
    let value = receipts
        .get(seq_key(owner, seq).as_slice())
        .map_err(StoreError::from)?
        .ok_or(PendingSendError::Corrupt("send request names no receipt"))?;
    let (stored, receipt) = decode_receipt(value.value())?;
    if stored != request_id {
        return Err(PendingSendError::Corrupt(
            "send receipt names another request",
        ));
    }
    Ok(receipt)
}

struct Reader<'bytes>(&'bytes [u8]);

impl<'bytes> Reader<'bytes> {
    fn take(&mut self, len: usize) -> Option<&'bytes [u8]> {
        if self.0.len() < len {
            return None;
        }
        let (taken, rest) = self.0.split_at(len);
        self.0 = rest;
        Some(taken)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N).and_then(|bytes| bytes.try_into().ok())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PendingSendError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("the send request committed already")]
    AlreadySent(SendReceipt),
    #[error("too many unsent messages are kept")]
    QuotaExceeded,
    #[error("invalid {0}")]
    Invalid(&'static str),
    #[error("corrupt {0}")]
    Corrupt(&'static str),
}

#[cfg(test)]
mod tests;
