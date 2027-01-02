//! What this device still has to send for its Yapps, each kept until it is out:
//!
//! - **Owed packets.** A DM update is stored with the friend packet it owes, in one write
//!   ([`owe_packet_in_write`]); the enqueue of that packet removes the row in its own write
//!   ([`settle_owed_packet_in_write`]). So a failure or a crash between the two leaves the packet
//!   owed, and it is queued once, in the author's sequence order.
//! - **Accepted updates.** What a page's `sendUpdate` was told is accepted waits here until it is
//!   authored, in the order the page sent it, whether or not the page is still open.
//! - **Owed setups.** What a Yapp this device publishes still needs here is kept before the
//!   publication: once its instance is known it is marked as hosted by this device and the values
//!   of its setup form become its first accepted update.
//!
//! Every body is sealed with this device's mini app key. Nothing here is synced or signed.

use std::collections::BTreeMap;

use hub_core::{
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomOperationId},
    webxdc::{DirectMessageAppUpdate, WEBXDC_UPDATE_CONTENT_TYPE, WebxdcInstanceId},
};
use redb::{ReadableDatabase, ReadableTable};
use serde::{Deserialize, Serialize};

use super::{
    INSTANCE_ID_BYTES, SealedUpdateRow, WebxdcStateError, WebxdcStateRepository, cursor_key,
    decode_instance, decode_update, instance_key, update_key,
};
use crate::schema;

const ROW_VERSION: u8 = 1;
/// The most updates of one instance that wait to be authored.
///
/// bound: live -- authoring a waiting update frees its slot; one past it is refused.
pub const WEBXDC_ACCEPTED_UPDATES_PER_INSTANCE: usize = 512;
/// The most setups that wait for their Yapp's instance.
///
/// bound: live -- a found or expired setup frees its slot; one past it is refused.
const OWED_SETUPS_PER_ACCOUNT: usize = 64;
/// What a setup row is sealed under: it has no instance yet.
const SETUP_SEAL_NAME: &str = "setup";

/// One friend packet an update this device authored still owes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebxdcOwedPacket {
    pub account: AccountId,
    pub peer: AccountId,
    pub instance: WebxdcInstanceId,
    pub author_serial: u64,
    /// The update's own time: the packet is signed at it, so the friend's devices judge the
    /// update's pace on the time the author's own window holds.
    pub signed_at_ms: u64,
    /// The encoded [`DirectMessageAppUpdate`].
    pub body: Vec<u8>,
}

/// Where a walk over the owed packets goes on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebxdcOwedPacketCursor(Vec<u8>);

impl WebxdcOwedPacket {
    fn key(&self) -> Vec<u8> {
        owed_packet_key(self.account, self.peer, &self.instance, self.author_serial)
    }

    /// The walk goes on with the packet after this one.
    #[must_use]
    pub fn next(&self) -> WebxdcOwedPacketCursor {
        WebxdcOwedPacketCursor(self.key())
    }

    /// The walk goes on with the next friend's packets.
    #[must_use]
    pub fn next_peer(&self) -> WebxdcOwedPacketCursor {
        let mut key = owed_packet_peer_prefix(self.account, self.peer);
        key.resize(key.len() + INSTANCE_ID_BYTES + 9, u8::MAX);
        WebxdcOwedPacketCursor(key)
    }
}

#[derive(Serialize, Deserialize)]
struct OwedPacketRow {
    signed_at_ms: u64,
    source: OwedPacketSource,
}

#[derive(Serialize, Deserialize)]
enum OwedPacketSource {
    /// The sealed body: a later checkpoint may release the update's own row before this is sent.
    Sealed(Vec<u8>),
    /// The stored update of this local serial ([`WebxdcStateRepository::owe_unsent_packets`]).
    Update { local_serial: u64 },
}

/// One update a page was told is accepted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebxdcAcceptedUpdate {
    /// The page's JSON text.
    pub payload: String,
    pub summary: String,
    pub checkpoint: bool,
}

/// The oldest waiting update of one instance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebxdcWaitingUpdate {
    pub seq: u64,
    pub update: WebxdcAcceptedUpdate,
    /// The lane sequence an earlier try signed it with, in a channel or app room.
    pub lane_sequence: Option<u64>,
}

#[derive(Serialize, Deserialize)]
struct AcceptedRow {
    lane_sequence: Option<u64>,
    sealed: Vec<u8>,
}

/// Where the Yapp of an owed setup is published.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WebxdcSetupPlace {
    Dm {
        peer: AccountId,
    },
    Channel {
        room_id: RoomId,
        channel_id: RoomChannelId,
    },
    AppRoom {
        room_id: RoomId,
        channel_id: RoomChannelId,
        /// The room's pin before the publication: another one makes the setup due.
        previous_pin: Option<RoomOperationId>,
    },
}

/// What a Yapp this device publishes still needs, until its instance is known.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebxdcOwedSetup {
    pub id: [u8; 16],
    pub place: WebxdcSetupPlace,
    pub bundle_hash: [u8; 32],
    pub created_at_ms: u64,
    /// The setup update's JSON text; none for a Yapp without setup fields.
    pub payload: Option<String>,
}

fn owed_packet_peer_prefix(account: AccountId, peer: AccountId) -> Vec<u8> {
    let mut key = account.as_bytes().to_vec();
    key.extend_from_slice(peer.as_bytes());
    key
}

fn owed_packet_key(
    account: AccountId,
    peer: AccountId,
    instance: &WebxdcInstanceId,
    author_serial: u64,
) -> Vec<u8> {
    let mut key = owed_packet_peer_prefix(account, peer);
    key.extend_from_slice(instance);
    key.extend_from_slice(&author_serial.to_be_bytes());
    key
}

fn decode_owed_packet_key(key: &[u8]) -> Option<(AccountId, WebxdcInstanceId, u64)> {
    let rest = key.get(AccountId::BYTE_LEN..)?;
    let (peer, rest) = rest.split_at_checked(AccountId::BYTE_LEN)?;
    let (instance, serial) = rest.split_at_checked(INSTANCE_ID_BYTES)?;
    Some((
        AccountId::from_bytes(peer.try_into().ok()?),
        instance.try_into().ok()?,
        u64::from_be_bytes(serial.try_into().ok()?),
    ))
}

fn accepted_key(account: AccountId, instance: &WebxdcInstanceId, seq: u64) -> Vec<u8> {
    update_key(account, instance, seq)
}

fn setup_key(account: AccountId, id: &[u8; 16]) -> Vec<u8> {
    let mut key = account.as_bytes().to_vec();
    key.extend_from_slice(id);
    key
}

fn encode_row<T: Serialize>(row: &T) -> Result<Vec<u8>, WebxdcStateError> {
    let encoded = postcard::to_allocvec(row)
        .map_err(|_| WebxdcStateError::Corrupt("outgoing row could not be encoded"))?;
    let mut row = Vec::with_capacity(1 + encoded.len());
    row.push(ROW_VERSION);
    row.extend_from_slice(&encoded);
    Ok(row)
}

fn decode_row<T: for<'de> Deserialize<'de>>(row: &[u8]) -> Result<T, WebxdcStateError> {
    match row.split_first() {
        Some((&ROW_VERSION, encoded)) => postcard::from_bytes(encoded)
            .map_err(|_| WebxdcStateError::Corrupt("outgoing row does not decode")),
        _ => Err(WebxdcStateError::Corrupt(
            "outgoing row version is unsupported",
        )),
    }
}

fn seal(
    key: &hub_crypto::WebxdcStorageKey,
    account: AccountId,
    name: &str,
    plaintext: &[u8],
) -> Result<Vec<u8>, WebxdcStateError> {
    key.seal(account, name, plaintext, &mut hub_crypto::OsEntropy)
        .map_err(|_| WebxdcStateError::Corrupt("outgoing row could not be sealed"))
}

fn open(
    key: &hub_crypto::WebxdcStorageKey,
    account: AccountId,
    name: &str,
    sealed: &[u8],
) -> Result<Vec<u8>, WebxdcStateError> {
    key.open(account, name, sealed)
        .map_err(|_| WebxdcStateError::Corrupt("outgoing row could not be opened"))
}

/// The rows of `table` under `prefix`: their keys, at most `limit`.
fn keys_under(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    prefix: &[u8],
    limit: usize,
) -> Result<Vec<Vec<u8>>, WebxdcStateError> {
    let mut keys = Vec::new();
    for entry in table.range::<&[u8]>(prefix..)? {
        let (key, _) = entry?;
        if keys.len() >= limit || !key.value().starts_with(prefix) {
            break;
        }
        keys.push(key.value().to_vec());
    }
    Ok(keys)
}

/// Keeps the friend packet of the update just stored in `write`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn owe_packet_in_write(
    write: &redb::WriteTransaction,
    key: &hub_crypto::WebxdcStorageKey,
    account: AccountId,
    peer: AccountId,
    instance: &WebxdcInstanceId,
    author_serial: u64,
    signed_at_ms: u64,
    body: &[u8],
) -> Result<(), WebxdcStateError> {
    let row = OwedPacketRow {
        signed_at_ms,
        source: OwedPacketSource::Sealed(seal(
            key,
            account,
            &data_encoding::HEXLOWER.encode(instance),
            body,
        )?),
    };
    write.open_table(schema::WEBXDC_OWED_PACKETS)?.insert(
        owed_packet_key(account, peer, instance, author_serial).as_slice(),
        encode_row(&row)?.as_slice(),
    )?;
    Ok(())
}

/// How many packets this device owes `peer`, counted up to `limit`.
pub(crate) fn owed_packets_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    limit: usize,
) -> Result<usize, WebxdcStateError> {
    let table = write.open_table(schema::WEBXDC_OWED_PACKETS)?;
    Ok(keys_under(&table, &owed_packet_peer_prefix(account, peer), limit)?.len())
}

/// Settles `packet` in the write that queues it; false when it is queued already.
pub(crate) fn settle_owed_packet_in_write(
    write: &redb::WriteTransaction,
    packet: &WebxdcOwedPacket,
) -> Result<bool, crate::StoreError> {
    Ok(write
        .open_table(schema::WEBXDC_OWED_PACKETS)?
        .remove(packet.key().as_slice())?
        .is_some())
}

/// Removes the accepted update `seq`, in the write that authors it.
pub(crate) fn remove_accepted_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    instance: &WebxdcInstanceId,
    seq: u64,
) -> Result<(), WebxdcStateError> {
    write
        .open_table(schema::WEBXDC_ACCEPTED_UPDATES)?
        .remove(accepted_key(account, instance, seq).as_slice())?;
    Ok(())
}

/// Notes the lane sequence the accepted update `seq` is about to be signed with.
pub(super) fn mark_accepted_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    instance: &WebxdcInstanceId,
    seq: u64,
    lane_sequence: u64,
) -> Result<(), WebxdcStateError> {
    let key = accepted_key(account, instance, seq);
    let mut table = write.open_table(schema::WEBXDC_ACCEPTED_UPDATES)?;
    let Some(mut row) = table
        .get(key.as_slice())?
        .map(|value| decode_row::<AcceptedRow>(value.value()))
        .transpose()?
    else {
        return Ok(());
    };
    row.lane_sequence = Some(lane_sequence);
    table.insert(key.as_slice(), encode_row(&row)?.as_slice())?;
    Ok(())
}

/// Drops every update of a deleted instance that waits to be authored.
pub(super) fn forget_accepted_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    instance: &WebxdcInstanceId,
) -> Result<(), WebxdcStateError> {
    let mut table = write.open_table(schema::WEBXDC_ACCEPTED_UPDATES)?;
    let keys = keys_under(&table, &instance_key(account, instance), usize::MAX)?;
    for key in keys {
        table.remove(key.as_slice())?;
    }
    Ok(())
}

/// The first of `rows` (author serial, signed time, local serial; in author order) for which no
/// packet was queued: packets go out one at a time, each after its update is stored and before
/// the next one is authored, so a sent one left a time between the two. Times up to `known_from`
/// prove nothing.
fn first_unsent(rows: &[(u64, u64, u64)], sent: &[u64], known_from: u64) -> Option<usize> {
    let mut next = 0;
    for (index, (_, signed_at_ms, _)) in rows.iter().enumerate() {
        while sent.get(next).is_some_and(|at| at < signed_at_ms) {
            next += 1;
        }
        let before = rows.get(index + 1).map_or(u64::MAX, |(_, at, _)| *at);
        if sent.get(next).is_some_and(|at| *at <= before) {
            next += 1;
        } else if *signed_at_ms > known_from {
            return Some(index);
        }
    }
    None
}

impl WebxdcStateRepository<'_> {
    /// The first owed packet of `account` after `after`, by friend, instance and author
    /// sequence. A row that can no longer be read is dropped: nothing can send it.
    pub fn next_owed_packet(
        &self,
        key: &hub_crypto::WebxdcStorageKey,
        account: AccountId,
        after: Option<&WebxdcOwedPacketCursor>,
    ) -> Result<Option<WebxdcOwedPacket>, WebxdcStateError> {
        loop {
            let unreadable = {
                let read = self.store.database().begin_read()?;
                let table = read.open_table(schema::WEBXDC_OWED_PACKETS)?;
                let start =
                    after.map_or_else(|| account.as_bytes().to_vec(), |cursor| cursor.0.clone());
                // The bound itself is the account's scan mark or a packet already walked.
                let found = table
                    .range::<&[u8]>((
                        std::ops::Bound::Excluded(start.as_slice()),
                        std::ops::Bound::Unbounded,
                    ))?
                    .next()
                    .transpose()?
                    .map(|(row_key, value)| (row_key.value().to_vec(), value.value().to_vec()))
                    .filter(|(row_key, _)| row_key.starts_with(account.as_bytes()));
                let Some((row_key, value)) = found else {
                    return Ok(None);
                };
                match read_owed_packet(&read, key, account, &row_key, &value)? {
                    Some(packet) => return Ok(Some(packet)),
                    None => row_key,
                }
            };
            tracing::warn!("an owed Yapp packet can no longer be read and is dropped");
            let write = crate::durable_write(&self.store.database())?;
            write
                .open_table(schema::WEBXDC_OWED_PACKETS)?
                .remove(unreadable.as_slice())?;
            write.commit()?;
        }
    }

    /// Once per account: owes again what an update of `device` stored before packets were owed
    /// never sent. This device's packet activity names every packet it queued, with its time; the
    /// first stored update of a DM instance without one, and every later one (the friend's
    /// devices keep what waits behind a gap for a day only), is owed. What the friend already
    /// holds it drops as a duplicate. An update a checkpoint released since is not stored any
    /// more, and a gap it left cannot be found here. Returns how many packets are owed.
    pub fn owe_unsent_packets(
        &self,
        account: AccountId,
        device: DeviceId,
    ) -> Result<usize, WebxdcStateError> {
        let mut owed = Vec::new();
        {
            let read = self.store.database().begin_read()?;
            if read
                .open_table(schema::WEBXDC_OWED_PACKETS)?
                .get(account.as_bytes().as_slice())?
                .is_some()
            {
                return Ok(0);
            }
            let sent = crate::local_packet_activity::sent_times_in_read(
                &read,
                account,
                WEBXDC_UPDATE_CONTENT_TYPE,
            )?;
            let instances = read.open_table(schema::WEBXDC_INSTANCES)?;
            let authors = read.open_table(schema::WEBXDC_UPDATE_AUTHORS)?;
            let updates = read.open_table(schema::WEBXDC_UPDATES)?;
            for entry in instances.range::<&[u8]>(account.as_bytes().as_slice()..)? {
                let (row_key, value) = entry?;
                if !row_key.value().starts_with(account.as_bytes()) {
                    break;
                }
                let Ok(record) = decode_instance(value.value()) else {
                    continue;
                };
                let Some(peer) = record.dm_peer() else {
                    continue;
                };
                let prefix = cursor_key(account, &record.instance, account, device);
                let mut rows = Vec::new();
                for entry in authors.range::<&[u8]>(prefix.as_slice()..)? {
                    let (row_key, value) = entry?;
                    let Some(serial) = row_key.value().strip_prefix(prefix.as_slice()) else {
                        break;
                    };
                    let (Ok(serial), Ok((local_serial, _))) = (
                        <[u8; 8]>::try_from(serial).map(u64::from_be_bytes),
                        super::decode_author_entry(value.value()),
                    ) else {
                        continue;
                    };
                    let signed_at_ms = updates
                        .get(update_key(account, &record.instance, local_serial).as_slice())?
                        .and_then(|row| {
                            let (_, encoded) = row.value().split_first()?;
                            postcard::from_bytes::<SealedUpdateRow>(encoded).ok()
                        })
                        .map(|row| row.signed_at_ms);
                    if let Some(signed_at_ms) = signed_at_ms {
                        rows.push((serial, signed_at_ms, local_serial));
                    }
                }
                let empty = Vec::new();
                let times = sent.by_peer.get(&peer).unwrap_or(&empty);
                if let Some(first) = first_unsent(&rows, times, sent.known_from_ms) {
                    for (serial, signed_at_ms, local_serial) in rows.drain(first..) {
                        owed.push((
                            owed_packet_key(account, peer, &record.instance, serial),
                            OwedPacketRow {
                                signed_at_ms,
                                source: OwedPacketSource::Update { local_serial },
                            },
                        ));
                    }
                }
            }
        }
        let write = crate::durable_write(&self.store.database())?;
        {
            let mut table = write.open_table(schema::WEBXDC_OWED_PACKETS)?;
            for (key, row) in &owed {
                if table.get(key.as_slice())?.is_none() {
                    table.insert(key.as_slice(), encode_row(row)?.as_slice())?;
                }
            }
            table.insert(account.as_bytes().as_slice(), [ROW_VERSION].as_slice())?;
        }
        write.commit()?;
        Ok(owed.len())
    }

    /// Whether `account` has anything of this module waiting: one key read per table.
    pub fn outgoing_waits(&self, account: AccountId) -> Result<bool, WebxdcStateError> {
        let read = self.store.database().begin_read()?;
        for definition in [
            schema::WEBXDC_OWED_PACKETS,
            schema::WEBXDC_ACCEPTED_UPDATES,
            schema::WEBXDC_OWED_SETUPS,
        ] {
            // The account's own key is the mark of its looked-through updates, not a row.
            let first = read
                .open_table(definition)?
                .range::<&[u8]>((
                    std::ops::Bound::Excluded(account.as_bytes().as_slice()),
                    std::ops::Bound::Unbounded,
                ))?
                .next()
                .transpose()?
                .is_some_and(|(key, _)| key.value().starts_with(account.as_bytes()));
            if first {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Keeps `updates` of `instance` after the ones that wait already, in one write. Returns how
    /// many were kept: past [`WEBXDC_ACCEPTED_UPDATES_PER_INSTANCE`] the rest is refused.
    pub fn put_accepted_updates(
        &self,
        key: &hub_crypto::WebxdcStorageKey,
        account: AccountId,
        instance: &WebxdcInstanceId,
        updates: &[WebxdcAcceptedUpdate],
    ) -> Result<usize, WebxdcStateError> {
        let write = crate::durable_write(&self.store.database())?;
        let kept = put_accepted_in_write(&write, key, account, instance, updates)?;
        write.commit()?;
        Ok(kept)
    }

    /// The instances of `account` with updates that wait to be authored.
    pub fn instances_with_accepted_updates(
        &self,
        account: AccountId,
    ) -> Result<Vec<WebxdcInstanceId>, WebxdcStateError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::WEBXDC_ACCEPTED_UPDATES)?;
        let mut instances = Vec::new();
        let mut start = account.as_bytes().to_vec();
        loop {
            let next = table
                .range::<&[u8]>(start.as_slice()..)?
                .next()
                .transpose()?
                .map(|(key, _)| key.value().to_vec());
            let Some(instance) = next
                .as_deref()
                .and_then(|key| key.strip_prefix(account.as_bytes().as_slice()))
                .and_then(|rest| rest.get(..INSTANCE_ID_BYTES))
                .and_then(|instance| WebxdcInstanceId::try_from(instance).ok())
            else {
                return Ok(instances);
            };
            instances.push(instance);
            start = accepted_key(account, &instance, u64::MAX);
            start.push(0);
        }
    }

    /// The oldest update of `instance` that waits to be authored. A row that can no longer be
    /// read is dropped: nothing can author it.
    pub fn next_accepted_update(
        &self,
        key: &hub_crypto::WebxdcStorageKey,
        account: AccountId,
        instance: &WebxdcInstanceId,
    ) -> Result<Option<WebxdcWaitingUpdate>, WebxdcStateError> {
        let prefix = instance_key(account, instance);
        loop {
            let found = {
                let read = self.store.database().begin_read()?;
                let table = read.open_table(schema::WEBXDC_ACCEPTED_UPDATES)?;
                table
                    .range::<&[u8]>(prefix.as_slice()..)?
                    .next()
                    .transpose()?
                    .map(|(key, value)| (key.value().to_vec(), value.value().to_vec()))
            };
            let Some((seq, value)) = found.and_then(|(row_key, value)| {
                let seq = row_key.strip_prefix(prefix.as_slice())?;
                Some((u64::from_be_bytes(seq.try_into().ok()?), value))
            }) else {
                return Ok(None);
            };
            let name = data_encoding::HEXLOWER.encode(instance);
            let waiting = decode_row::<AcceptedRow>(&value).and_then(|row| {
                let plaintext = open(key, account, &name, &row.sealed)?;
                let update = postcard::from_bytes(&plaintext)
                    .map_err(|_| WebxdcStateError::Corrupt("accepted update does not decode"))?;
                Ok(WebxdcWaitingUpdate {
                    seq,
                    update,
                    lane_sequence: row.lane_sequence,
                })
            });
            match waiting {
                Ok(waiting) => return Ok(Some(waiting)),
                Err(error) => {
                    tracing::warn!(?error, "an accepted Yapp update is dropped");
                    self.remove_accepted_update(account, instance, seq)?;
                }
            }
        }
    }

    /// Removes the accepted update `seq`: it is authored, or refused for good.
    pub fn remove_accepted_update(
        &self,
        account: AccountId,
        instance: &WebxdcInstanceId,
        seq: u64,
    ) -> Result<(), WebxdcStateError> {
        let write = crate::durable_write(&self.store.database())?;
        remove_accepted_in_write(&write, account, instance, seq)?;
        write.commit()?;
        Ok(())
    }

    /// Whether this device's update of lane sequence `sequence` is part of `instance`: it is
    /// held, or a later checkpoint of this device released it.
    pub fn own_lane_update_landed(
        &self,
        account: AccountId,
        instance: &WebxdcInstanceId,
        device: DeviceId,
        sequence: u64,
    ) -> Result<bool, WebxdcStateError> {
        let read = self.store.database().begin_read()?;
        if read
            .open_table(schema::WEBXDC_UPDATE_AUTHORS)?
            .get(super::author_key(account, instance, account, device, sequence).as_slice())?
            .is_some()
        {
            return Ok(true);
        }
        let share = read
            .open_table(schema::WEBXDC_UPDATE_USAGE)?
            .get(cursor_key(account, instance, account, device).as_slice())?
            .map(|value| super::AuthorShare::decode(value.value()))
            .transpose()?
            .unwrap_or_default();
        Ok(share.checkpoint > sequence)
    }

    /// Keeps the setup of a Yapp about to be published.
    pub fn put_owed_setup(
        &self,
        key: &hub_crypto::WebxdcStorageKey,
        account: AccountId,
        setup: &WebxdcOwedSetup,
    ) -> Result<(), WebxdcStateError> {
        let plaintext = postcard::to_allocvec(setup)
            .map_err(|_| WebxdcStateError::Corrupt("setup row could not be encoded"))?;
        let sealed = seal(key, account, SETUP_SEAL_NAME, &plaintext)?;
        let write = crate::durable_write(&self.store.database())?;
        {
            let mut table = write.open_table(schema::WEBXDC_OWED_SETUPS)?;
            if keys_under(&table, account.as_bytes(), OWED_SETUPS_PER_ACCOUNT)?.len()
                >= OWED_SETUPS_PER_ACCOUNT
            {
                return Err(WebxdcStateError::WaitingFull);
            }
            table.insert(
                setup_key(account, &setup.id).as_slice(),
                encode_row(&sealed)?.as_slice(),
            )?;
        }
        write.commit()?;
        Ok(())
    }

    /// Every setup that waits for its Yapp's instance. A row that can no longer be read is
    /// dropped.
    pub fn owed_setups(
        &self,
        key: &hub_crypto::WebxdcStorageKey,
        account: AccountId,
    ) -> Result<Vec<WebxdcOwedSetup>, WebxdcStateError> {
        let mut setups = Vec::new();
        let mut unreadable = Vec::new();
        {
            let read = self.store.database().begin_read()?;
            let table = read.open_table(schema::WEBXDC_OWED_SETUPS)?;
            for entry in table.range::<&[u8]>(account.as_bytes().as_slice()..)? {
                let (row_key, value) = entry?;
                if !row_key.value().starts_with(account.as_bytes()) {
                    break;
                }
                let setup = decode_row::<Vec<u8>>(value.value())
                    .and_then(|sealed| open(key, account, SETUP_SEAL_NAME, &sealed))
                    .ok()
                    .and_then(|plaintext| postcard::from_bytes(&plaintext).ok());
                match setup {
                    Some(setup) => setups.push(setup),
                    None => unreadable.push(row_key.value().to_vec()),
                }
            }
        }
        if !unreadable.is_empty() {
            tracing::warn!("an unreadable Yapp setup is dropped");
            let write = crate::durable_write(&self.store.database())?;
            {
                let mut table = write.open_table(schema::WEBXDC_OWED_SETUPS)?;
                for row_key in unreadable {
                    table.remove(row_key.as_slice())?;
                }
            }
            write.commit()?;
        }
        Ok(setups)
    }

    /// The setup's Yapp is `instance`: this device hosts it from now on and the setup values
    /// become its next accepted update, in the write that removes the setup. False when another
    /// pass did it already.
    pub fn settle_owed_setup(
        &self,
        key: &hub_crypto::WebxdcStorageKey,
        account: AccountId,
        setup: &WebxdcOwedSetup,
        instance: &WebxdcInstanceId,
    ) -> Result<bool, WebxdcStateError> {
        let write = crate::durable_write(&self.store.database())?;
        let waited = write
            .open_table(schema::WEBXDC_OWED_SETUPS)?
            .remove(setup_key(account, &setup.id).as_slice())?
            .is_some();
        if !waited {
            return Ok(false);
        }
        write
            .open_table(schema::WEBXDC_HOSTED_INSTANCES)?
            .insert(instance_key(account, instance).as_slice(), [].as_slice())?;
        if let Some(payload) = &setup.payload {
            let update = WebxdcAcceptedUpdate {
                payload: payload.clone(),
                summary: String::new(),
                checkpoint: false,
            };
            if put_accepted_in_write(&write, key, account, instance, &[update])? != 1 {
                return Err(WebxdcStateError::WaitingFull);
            }
        }
        write.commit()?;
        Ok(true)
    }

    /// Drops a setup whose Yapp was not published.
    pub fn forget_owed_setup(
        &self,
        account: AccountId,
        id: &[u8; 16],
    ) -> Result<(), WebxdcStateError> {
        let write = crate::durable_write(&self.store.database())?;
        write
            .open_table(schema::WEBXDC_OWED_SETUPS)?
            .remove(setup_key(account, id).as_slice())?;
        write.commit()?;
        Ok(())
    }
}

/// The packet a row stands for; `None` when it can no longer be read.
fn read_owed_packet(
    read: &redb::ReadTransaction,
    key: &hub_crypto::WebxdcStorageKey,
    account: AccountId,
    row_key: &[u8],
    value: &[u8],
) -> Result<Option<WebxdcOwedPacket>, WebxdcStateError> {
    let (Some((peer, instance, author_serial)), Ok(row)) = (
        decode_owed_packet_key(row_key),
        decode_row::<OwedPacketRow>(value),
    ) else {
        return Ok(None);
    };
    let body = match row.source {
        OwedPacketSource::Sealed(sealed) => open(
            key,
            account,
            &data_encoding::HEXLOWER.encode(&instance),
            &sealed,
        )
        .ok(),
        OwedPacketSource::Update { local_serial } => read
            .open_table(schema::WEBXDC_UPDATES)?
            .get(update_key(account, &instance, local_serial).as_slice())?
            .and_then(|row| decode_update(row.value(), key, account, &instance).ok())
            .filter(|update| update.author_serial == author_serial)
            .and_then(|update| {
                DirectMessageAppUpdate::encode(
                    instance,
                    update.author_serial,
                    &update.payload,
                    &update.summary,
                    update.seen,
                    update.checkpoint,
                )
                .ok()
            }),
    };
    Ok(body.map(|body| WebxdcOwedPacket {
        account,
        peer,
        instance,
        author_serial,
        signed_at_ms: row.signed_at_ms,
        body,
    }))
}

fn put_accepted_in_write(
    write: &redb::WriteTransaction,
    key: &hub_crypto::WebxdcStorageKey,
    account: AccountId,
    instance: &WebxdcInstanceId,
    updates: &[WebxdcAcceptedUpdate],
) -> Result<usize, WebxdcStateError> {
    let prefix = instance_key(account, instance);
    let name = data_encoding::HEXLOWER.encode(instance);
    let mut table = write.open_table(schema::WEBXDC_ACCEPTED_UPDATES)?;
    let held = keys_under(&table, &prefix, WEBXDC_ACCEPTED_UPDATES_PER_INSTANCE)?;
    let mut seq = held
        .last()
        .and_then(|key| key.strip_prefix(prefix.as_slice()))
        .and_then(|seq| <[u8; 8]>::try_from(seq).ok())
        .map_or(0, u64::from_be_bytes);
    let room = WEBXDC_ACCEPTED_UPDATES_PER_INSTANCE - held.len();
    let kept = updates.len().min(room);
    for update in &updates[..kept] {
        seq = seq
            .checked_add(1)
            .ok_or(WebxdcStateError::Corrupt("accepted sequence is exhausted"))?;
        let plaintext = postcard::to_allocvec(update)
            .map_err(|_| WebxdcStateError::Corrupt("accepted update could not be encoded"))?;
        let row = AcceptedRow {
            lane_sequence: None,
            sealed: seal(key, account, &name, &plaintext)?,
        };
        table.insert(
            accepted_key(account, instance, seq).as_slice(),
            encode_row(&row)?.as_slice(),
        )?;
    }
    Ok(kept)
}

/// The times this account's packets of one content type were queued at, by friend.
#[derive(Default)]
pub(crate) struct SentTimes {
    /// Ascending.
    pub(crate) by_peer: BTreeMap<AccountId, Vec<u64>>,
    /// A packet queued at or before this may have left the record.
    pub(crate) known_from_ms: u64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Store, WebxdcAuthorOutcome, WebxdcBundleRef, WebxdcInstance, WebxdcPlace};
    use hub_core::ids::{CiphertextBlobHash, ContentId, DeliveryId};

    const ACCOUNT: AccountId = AccountId::from_bytes([1; 32]);
    const PEER: AccountId = AccountId::from_bytes([2; 32]);
    const DEVICE: DeviceId = DeviceId::from_bytes([3; 32]);

    fn key() -> &'static hub_crypto::WebxdcStorageKey {
        static KEY: std::sync::OnceLock<hub_crypto::WebxdcStorageKey> = std::sync::OnceLock::new();
        KEY.get_or_init(|| {
            hub_crypto::WebxdcStorageKey::for_device(
                &hub_crypto::DeviceKeyBundle::generate(1, &mut hub_crypto::OsEntropy).unwrap(),
            )
        })
    }

    fn open_store() -> (Store, WebxdcInstanceId, tempfile::TempDir) {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let salt = [0x15; 32];
        let instance = hub_core::webxdc::dm_instance_id(ACCOUNT, PEER, &salt);
        let record = WebxdcInstance {
            account: ACCOUNT,
            instance,
            created_by: ACCOUNT,
            place: WebxdcPlace::Dm {
                peer: PEER,
                message_delivery_id: DeliveryId::from_bytes([4; 16]),
            },
            salt,
            manifest_name: "App".to_owned(),
            icon_hash: None,
            bundle_hash: [5; 32],
            bundle: WebxdcBundleRef {
                content_id: ContentId::from_bytes([6; 32]),
                ciphertext_blob_hash: CiphertextBlobHash::from_bytes([7; 32]),
                ciphertext_bytes: 2,
                plaintext_bytes: 1,
                file_name: "app.xdc".to_owned(),
                media_type: "application/x-webxdc".to_owned(),
            },
            next_sequence: 1,
            next_serial: 1,
            dropped_updates: 0,
            last_seen_serial: 0,
            created_at_ms: 1,
            mode: Default::default(),
        };
        assert!(
            store
                .webxdc_state()
                .insert_instance(key(), &record)
                .unwrap()
        );
        (store, instance, temp)
    }

    fn author(
        store: &Store,
        instance: &WebxdcInstanceId,
        n: u64,
        checkpoint: bool,
        accepted: Option<u64>,
    ) {
        let outcome = store
            .message_archive()
            .author_app_update(
                ACCOUNT,
                PEER,
                instance,
                DEVICE,
                key(),
                format!(r#"{{"n":{n}}}"#).into_bytes(),
                String::new(),
                Vec::new(),
                checkpoint,
                1_000 * n,
                accepted,
            )
            .unwrap();
        assert!(
            matches!(outcome, WebxdcAuthorOutcome::Authored { .. }),
            "{outcome:?}"
        );
    }

    /// Every owed packet, as a walk reads them: (author sequence, signed time, payload).
    fn owed(store: &Store) -> Vec<(u64, u64, String)> {
        let mut found = Vec::new();
        let mut after = None;
        while let Some(packet) = store
            .webxdc_state()
            .next_owed_packet(key(), ACCOUNT, after.as_ref())
            .unwrap()
        {
            let body =
                hub_core::codec::decode_canonical_body::<DirectMessageAppUpdate>(&packet.body)
                    .unwrap();
            assert_eq!(body.serial, packet.author_serial);
            after = Some(packet.next());
            found.push((
                packet.author_serial,
                packet.signed_at_ms,
                String::from_utf8(body.payload.as_slice().to_vec()).unwrap(),
            ));
        }
        found
    }

    fn settle(store: &Store, serial: u64) -> bool {
        let packet = store
            .webxdc_state()
            .next_owed_packet(key(), ACCOUNT, None)
            .unwrap();
        let Some(packet) = packet.filter(|packet| packet.author_serial == serial) else {
            return false;
        };
        let write = crate::durable_write(&store.database()).unwrap();
        let settled = settle_owed_packet_in_write(&write, &packet).unwrap();
        assert!(!settle_owed_packet_in_write(&write, &packet).unwrap());
        write.commit().unwrap();
        settled
    }

    /// The packet an update owes is stored with the update, outlives a restart and a checkpoint
    /// that releases the update's own row, and leaves in order and once.
    #[test]
    fn an_authored_update_owes_its_packet_until_it_is_queued() {
        let (store, instance, temp) = open_store();
        author(&store, &instance, 1, false, None);
        author(&store, &instance, 2, false, None);
        author(&store, &instance, 3, true, None);
        drop(store);
        let store = Store::open(Some(temp.path())).unwrap();
        assert_eq!(
            owed(&store),
            [
                (1, 1_000, r#"{"n":1}"#.to_owned()),
                (2, 2_000, r#"{"n":2}"#.to_owned()),
                (3, 3_000, r#"{"n":3}"#.to_owned()),
            ]
        );
        assert!(settle(&store, 1));
        assert!(!settle(&store, 1));
        assert!(settle(&store, 2));
        assert_eq!(owed(&store).len(), 1);
        assert!(settle(&store, 3));
        assert!(!store.webxdc_state().outgoing_waits(ACCOUNT).unwrap());
    }

    #[test]
    fn the_first_update_without_a_packet_is_found_by_the_times_between() {
        let rows = [(1, 100, 1), (2, 200, 2), (3, 300, 3), (4, 400, 4)];
        assert_eq!(first_unsent(&rows, &[101, 201, 301, 401], 0), None);
        assert_eq!(first_unsent(&rows, &[101, 301, 401], 0), Some(1));
        assert_eq!(first_unsent(&rows, &[101, 201, 301], 0), Some(3));
        // What came before the oldest time on record proves nothing.
        assert_eq!(first_unsent(&rows, &[301, 401], 250), None);
        assert_eq!(first_unsent(&rows, &[401], 250), Some(2));
    }

    /// A store written before packets were owed: an update whose packet never went out is owed
    /// with every later one, once, and a store where all went out owes nothing.
    #[test]
    fn updates_an_earlier_version_never_sent_are_owed_once() {
        for lost in [None, Some(2)] {
            let (store, instance, temp) = open_store();
            for n in 1..=3 {
                author(&store, &instance, n, false, None);
            }
            // What the earlier version left: no owed rows, and an activity row per queued packet.
            let write = crate::durable_write(&store.database()).unwrap();
            write.delete_table(schema::WEBXDC_OWED_PACKETS).unwrap();
            for n in (1..=3).filter(|n| Some(*n) != lost) {
                crate::local_packet_activity::insert_in_write(
                    &write,
                    &crate::PacketActivityRecord {
                        account_id: ACCOUNT,
                        direction: hub_core::wire::ActivityDirection::SENT,
                        author_device_id: DEVICE,
                        author_device_generation: 1,
                        peer_account: PEER,
                        delivery_id: DeliveryId::from_bytes([n as u8; 16]),
                        packet_id: hub_core::ids::PacketId::from_bytes([n as u8; 32]),
                        delivery_revision: 0,
                        packet_kind: hub_core::wire::PacketKind::GENERIC,
                        content_type: hub_core::wire::ContentType::new(
                            WEBXDC_UPDATE_CONTENT_TYPE.to_owned(),
                        )
                        .unwrap(),
                        byte_count: 10,
                        created_at_ms: 1_000 * n + 5,
                    },
                )
                .unwrap();
            }
            write.commit().unwrap();
            drop(store);
            let store = Store::open(Some(temp.path())).unwrap();
            let state = store.webxdc_state();
            let found = state.owe_unsent_packets(ACCOUNT, DEVICE).unwrap();
            let serials: Vec<u64> = owed(&store).iter().map(|(serial, _, _)| *serial).collect();
            match lost {
                None => assert_eq!((found, serials), (0, vec![])),
                Some(_) => assert_eq!((found, serials), (2, vec![2, 3])),
            }
            for serial in 2..=3 {
                settle(&store, serial);
            }
            assert_eq!(state.owe_unsent_packets(ACCOUNT, DEVICE).unwrap(), 0);
            assert!(owed(&store).is_empty(), "the log is looked through once");
        }
    }

    fn accepted(n: u64) -> WebxdcAcceptedUpdate {
        WebxdcAcceptedUpdate {
            payload: format!(r#"{{"n":{n}}}"#),
            summary: String::new(),
            checkpoint: false,
        }
    }

    /// Accepted updates wait in order across a restart, within their bound; the one that is
    /// authored leaves in the write that stores it.
    #[test]
    fn accepted_updates_wait_in_order_and_leave_with_their_authoring() {
        let (store, instance, temp) = open_store();
        let state = store.webxdc_state();
        let all: Vec<_> = (1..=WEBXDC_ACCEPTED_UPDATES_PER_INSTANCE as u64 + 3)
            .map(accepted)
            .collect();
        assert_eq!(
            state
                .put_accepted_updates(key(), ACCOUNT, &instance, &all[..2])
                .unwrap(),
            2
        );
        assert_eq!(
            state
                .put_accepted_updates(key(), ACCOUNT, &instance, &all[2..])
                .unwrap(),
            WEBXDC_ACCEPTED_UPDATES_PER_INSTANCE - 2
        );
        drop(store);
        let store = Store::open(Some(temp.path())).unwrap();
        let state = store.webxdc_state();
        assert_eq!(
            state.instances_with_accepted_updates(ACCOUNT).unwrap(),
            [instance]
        );
        for n in 1..=3 {
            let waiting = state
                .next_accepted_update(key(), ACCOUNT, &instance)
                .unwrap()
                .unwrap();
            assert_eq!(waiting.update, accepted(n));
            author(&store, &instance, n, false, Some(waiting.seq));
        }
        assert_eq!(
            state
                .next_accepted_update(key(), ACCOUNT, &instance)
                .unwrap()
                .unwrap()
                .update,
            accepted(4)
        );
        // The Yapp is removed: nothing of it is sent any more.
        assert!(state.remove_instance(ACCOUNT, &instance).unwrap());
        assert!(
            state
                .instances_with_accepted_updates(ACCOUNT)
                .unwrap()
                .is_empty()
        );
    }

    /// A setup becomes its instance's accepted update and hosting mark once.
    #[test]
    fn an_owed_setup_settles_once() {
        let (store, instance, temp) = open_store();
        let setup = WebxdcOwedSetup {
            id: [9; 16],
            place: WebxdcSetupPlace::Dm { peer: PEER },
            bundle_hash: [5; 32],
            created_at_ms: 7,
            payload: Some(r#"{"setup":{}}"#.to_owned()),
        };
        store
            .webxdc_state()
            .put_owed_setup(key(), ACCOUNT, &setup)
            .unwrap();
        drop(store);
        let store = Store::open(Some(temp.path())).unwrap();
        let state = store.webxdc_state();
        assert_eq!(
            state.owed_setups(key(), ACCOUNT).unwrap(),
            std::slice::from_ref(&setup)
        );
        assert!(
            state
                .settle_owed_setup(key(), ACCOUNT, &setup, &instance)
                .unwrap()
        );
        assert!(
            !state
                .settle_owed_setup(key(), ACCOUNT, &setup, &instance)
                .unwrap()
        );
        assert!(state.owed_setups(key(), ACCOUNT).unwrap().is_empty());
        assert!(state.is_hosted(ACCOUNT, &instance).unwrap());
        let waiting = state
            .next_accepted_update(key(), ACCOUNT, &instance)
            .unwrap()
            .unwrap();
        assert_eq!(waiting.update.payload, r#"{"setup":{}}"#);
        state
            .remove_accepted_update(ACCOUNT, &instance, waiting.seq)
            .unwrap();
        assert!(!state.outgoing_waits(ACCOUNT).unwrap());
    }
}
