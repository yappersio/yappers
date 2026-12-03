//! Device-local member state for Space push (#170): which wakers this device
//! granted, their stable WAKE grant ids and revisions, the registration
//! revision it last sent, and the one random push route tag the Space
//! registration names. None of it travels as a Space record; only the member
//! device and its own data directory hold it.

use hub_core::{
    ids::{AccountId, DeviceId, RoomChannelId, RoomId},
    mailbox::ids::{AllocationId, GrantId},
    space_wake::SpaceWakeRegistration,
};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};
use serde::{Deserialize, Serialize};

use crate::{Store, StoreError, schema};

const VALUE_VERSION: u16 = 1;
/// A defensive per-device cap: four times the Spaces one account's directory
/// may list at once.
///
/// bound: live -- follows the live Spaces and member devices; freed on leave.
pub const MAX_SPACE_WAKE_MEMBERS: usize = 4 * hub_core::limits::SPACE_DIRECTORY_ROOMS;
/// bound: live -- follows the live Spaces and member devices; freed on leave.
const MAX_ROUTE_ENTRIES: usize = MAX_SPACE_WAKE_MEMBERS;
/// The largest persistent member record one room may carry.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_SPACE_WAKE_MEMBER_BYTES: usize = 8 * 1024;
/// The largest persistent waker-side registration one member device may carry.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const MAX_SPACE_WAKE_REGISTRATION_BYTES: usize =
    hub_core::space_wake::SPACE_WAKE_REGISTRATION_BODY_BYTES + 2;
/// A defensive per-room cap on one row per member device: sixteen times the
/// five-thousand-member design point.
///
/// bound: live -- follows the live Spaces and member devices; freed on leave.
pub const MAX_SPACE_WAKE_REGISTRATIONS_PER_ROOM: usize = 16_384;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
const MAX_WAKERS: usize = 4;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
const MAX_REGISTRATIONS: usize = 2;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
const MAX_CHANNELS: usize = hub_core::space_wake::SPACE_WAKE_CHANNELS;

/// One channel's local notification choice, as last sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceWakeChannelChoice {
    pub channel: RoomChannelId,
    pub all: bool,
}

/// One WAKE grant this device installed for one waker at one mailbox.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceWakeWakerRecord {
    pub endpoint: [u8; 32],
    pub allocation: AllocationId,
    pub grant_id: GrantId,
    pub not_after_ms: u64,
    /// The mailbox endpoint last sent in the registration.
    pub mailbox_endpoint: [u8; 32],
    /// The mailbox relay hint last sent in the registration.
    pub relay_hint: Vec<u8>,
    /// When presence last showed this waker online; zero before the first.
    pub last_seen_ms: u64,
    /// The newest WAKE grant revision this device composed for the row; kept
    /// after a revoke so a re-activation never restarts at 1.
    pub revision: u32,
    /// Whether the newest composed decision is active.
    pub active: bool,
}

/// The last registration revision this device sent to one waker, with what a
/// later clear needs to seal and address it after the waker left presence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceWakeRegistrationRecord {
    pub endpoint: [u8; 32],
    pub account: AccountId,
    pub device: [u8; 32],
    pub encryption_key: [u8; 32],
    pub revision: u32,
    pub issued_at_ms: u64,
}

/// One member device's current registration, as a waker stores it locally.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceWakeWakerRegistration {
    pub room: RoomId,
    pub account: AccountId,
    pub device: DeviceId,
    pub registration: SpaceWakeRegistration,
}

/// Everything this device remembers about one Space's push registration.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceWakeMemberRecord {
    /// The random push route tag this account's registrations carry.
    pub route: [u8; 8],
    /// The last registration revision; zero before the first.
    pub revision: u32,
    /// Last sent level: 0 unset, 1 mentions, 2 all.
    pub level: u8,
    /// Last sent channel choices, strictly ascending by channel.
    pub channels: Vec<SpaceWakeChannelChoice>,
    /// Current grants, at most two wakers across two mailboxes.
    pub wakers: Vec<SpaceWakeWakerRecord>,
    /// Last sent registrations, at most two wakers.
    pub registrations: Vec<SpaceWakeRegistrationRecord>,
}

impl SpaceWakeMemberRecord {
    fn validate(&self) -> Result<(), SpaceWakeStoreError> {
        if self.route == [0; 8] {
            return Err(SpaceWakeStoreError::InvalidRecord);
        }
        if self.level > 2
            || self.channels.len() > MAX_CHANNELS
            || self.wakers.len() > MAX_WAKERS
            || self.registrations.len() > MAX_REGISTRATIONS
        {
            return Err(SpaceWakeStoreError::InvalidRecord);
        }
        if self
            .channels
            .windows(2)
            .any(|pair| pair[0].channel >= pair[1].channel)
            || self
                .channels
                .iter()
                .any(|choice| choice.channel.as_bytes().iter().all(|byte| *byte == 0))
        {
            return Err(SpaceWakeStoreError::InvalidRecord);
        }
        let mut wakers = self
            .wakers
            .iter()
            .map(|waker| (waker.endpoint, waker.allocation))
            .collect::<Vec<_>>();
        wakers.sort_unstable();
        wakers.dedup();
        if wakers.len() != self.wakers.len()
            || self.wakers.iter().any(|waker| {
                waker.endpoint == [0; 32]
                    || waker.grant_id.is_zero()
                    || waker.not_after_ms == 0
                    || waker.mailbox_endpoint == [0; 32]
                    || waker.relay_hint.len() > 256
                    || waker.revision == 0
            })
        {
            return Err(SpaceWakeStoreError::InvalidRecord);
        }
        let mut registrations = self
            .registrations
            .iter()
            .map(|registration| registration.endpoint)
            .collect::<Vec<_>>();
        registrations.sort_unstable();
        registrations.dedup();
        if registrations.len() != self.registrations.len()
            || self.registrations.iter().any(|registration| {
                registration.endpoint == [0; 32]
                    || registration
                        .account
                        .as_bytes()
                        .iter()
                        .all(|byte| *byte == 0)
                    || registration.device == [0; 32]
                    || registration.encryption_key == [0; 32]
                    || registration.revision == 0
                    || registration.issued_at_ms == 0
            })
        {
            return Err(SpaceWakeStoreError::InvalidRecord);
        }
        Ok(())
    }
}

impl Store {
    /// This account's saved member state for `room_id`.
    pub fn space_wake_member(
        &self,
        account: AccountId,
        room_id: RoomId,
    ) -> Result<Option<SpaceWakeMemberRecord>, SpaceWakeStoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::SPACE_WAKE_MEMBERS)?;
        table
            .get(member_key(account, room_id).as_slice())?
            .map(|value| decode_value(value.value()))
            .transpose()
    }

    /// Every room this account has a saved member state for.
    pub fn space_wake_member_rooms(
        &self,
        account: AccountId,
    ) -> Result<Vec<RoomId>, SpaceWakeStoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::SPACE_WAKE_MEMBERS)?;
        let mut rooms = Vec::new();
        for row in table.iter()? {
            let (key, _) = row?;
            let key = key.value();
            let Some((owner, room)) = key.split_first_chunk::<32>() else {
                return Err(SpaceWakeStoreError::Corrupt);
            };
            if *owner != account.into_bytes() {
                continue;
            }
            let room: &[u8; 32] = room.try_into().map_err(|_| SpaceWakeStoreError::Corrupt)?;
            rooms.push(RoomId::from_bytes(*room));
        }
        Ok(rooms)
    }

    /// Replaces this account's member state for `room_id`.
    pub fn set_space_wake_member(
        &self,
        account: AccountId,
        room_id: RoomId,
        record: &SpaceWakeMemberRecord,
    ) -> Result<(), SpaceWakeStoreError> {
        record.validate()?;
        let body = postcard::to_allocvec(record).map_err(|_| SpaceWakeStoreError::InvalidRecord)?;
        if body.len() > MAX_SPACE_WAKE_MEMBER_BYTES {
            return Err(SpaceWakeStoreError::QuotaExceeded);
        }
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        {
            let mut table = write.open_table(schema::SPACE_WAKE_MEMBERS)?;
            let key = member_key(account, room_id);
            if table.get(key.as_slice())?.is_none() {
                let prefix = account.as_bytes();
                let mut held = 0_u64;
                for row in table.range(prefix.as_slice()..)? {
                    let (key, _) = row?;
                    if !key.value().starts_with(prefix) {
                        break;
                    }
                    held += 1;
                }
                ensure_capacity(held, MAX_SPACE_WAKE_MEMBERS)?;
            }
            let mut value = Vec::with_capacity(2 + body.len());
            value.extend_from_slice(&VALUE_VERSION.to_be_bytes());
            value.extend_from_slice(&body);
            table.insert(key.as_slice(), value.as_slice())?;
        }
        write.commit()?;
        Ok(())
    }

    /// Removes this account's member state for `room_id`, if any.
    pub fn delete_space_wake_member(
        &self,
        account: AccountId,
        room_id: RoomId,
    ) -> Result<(), SpaceWakeStoreError> {
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        {
            let mut table = write.open_table(schema::SPACE_WAKE_MEMBERS)?;
            table.remove(member_key(account, room_id).as_slice())?;
        }
        write.commit()?;
        Ok(())
    }

    /// Every member device registration this waker holds for `room_id`.
    pub fn space_wake_registrations(
        &self,
        room_id: RoomId,
    ) -> Result<Vec<SpaceWakeWakerRegistration>, SpaceWakeStoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::SPACE_WAKE_REGISTRATIONS)?;
        let prefix = room_id.as_bytes().as_slice();
        let mut rows = Vec::new();
        for row in table.range(prefix..)? {
            let (key, value) = row?;
            let key = key.value();
            if !key.starts_with(prefix) {
                break;
            }
            let (account, device) = waker_key_parts(key)?;
            let registration = decode_registration(value.value())?;
            rows.push(SpaceWakeWakerRegistration {
                room: room_id,
                account,
                device,
                registration,
            });
            if rows.len() > MAX_SPACE_WAKE_REGISTRATIONS_PER_ROOM {
                return Err(SpaceWakeStoreError::Corrupt);
            }
        }
        Ok(rows)
    }

    /// One member device's registration at this waker, if any.
    pub fn space_wake_registration(
        &self,
        room_id: RoomId,
        account: AccountId,
        device: DeviceId,
    ) -> Result<Option<SpaceWakeRegistration>, SpaceWakeStoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::SPACE_WAKE_REGISTRATIONS)?;
        table
            .get(waker_key(room_id, account, device).as_slice())?
            .map(|value| decode_registration(value.value()))
            .transpose()
    }

    /// Stores `registration` for one member device when it is newer than the
    /// row held, returning the revision the waker now holds. An equal revision
    /// replaces nothing; a lower one is stale.
    pub fn set_space_wake_registration(
        &self,
        room_id: RoomId,
        account: AccountId,
        device: DeviceId,
        registration: &SpaceWakeRegistration,
    ) -> Result<u32, SpaceWakeStoreError> {
        validate_waker_registration(room_id, registration)?;
        let body =
            postcard::to_allocvec(registration).map_err(|_| SpaceWakeStoreError::InvalidRecord)?;
        if body.len() > MAX_SPACE_WAKE_REGISTRATION_BYTES {
            return Err(SpaceWakeStoreError::QuotaExceeded);
        }
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        let key = waker_key(room_id, account, device);
        let floor = {
            let table = write.open_table(schema::SPACE_WAKE_REGISTRATIONS)?;
            let held = table
                .get(key.as_slice())?
                .map(|value| decode_registration(value.value()))
                .transpose()?
                .map_or(0, |existing| existing.revision);
            let cleared = write
                .open_table(schema::SPACE_WAKE_CLEARED_REGISTRATIONS)?
                .get(key.as_slice())?
                .map(|value| decode_cleared(value.value()))
                .transpose()?
                .unwrap_or(0);
            held.max(cleared)
        };
        if floor >= registration.revision {
            return Ok(floor);
        }
        let mut table = write.open_table(schema::SPACE_WAKE_REGISTRATIONS)?;
        let new = table.get(key.as_slice())?.is_none();
        if new {
            let counts = write.open_table(schema::SPACE_WAKE_REGISTRATION_COUNTS)?;
            let count = counts
                .get(room_id.as_bytes().as_slice())?
                .map(|value| decode_count(value.value()))
                .transpose()?
                .unwrap_or(0);
            ensure_capacity(count, MAX_SPACE_WAKE_REGISTRATIONS_PER_ROOM)?;
            drop(counts);
        }
        let mut value = Vec::with_capacity(2 + body.len());
        value.extend_from_slice(&VALUE_VERSION.to_be_bytes());
        value.extend_from_slice(&body);
        table.insert(key.as_slice(), value.as_slice())?;
        drop(table);
        if new {
            let mut counts = write.open_table(schema::SPACE_WAKE_REGISTRATION_COUNTS)?;
            let count = counts
                .get(room_id.as_bytes().as_slice())?
                .map(|value| decode_count(value.value()))
                .transpose()?
                .unwrap_or(0);
            counts.insert(
                room_id.as_bytes().as_slice(),
                count.saturating_add(1).to_be_bytes().as_slice(),
            )?;
        }
        write.commit()?;
        Ok(registration.revision)
    }

    /// Clears one member device's registration when `revision` is newer than
    /// the row held, returning the revision the waker holds afterwards.
    pub fn clear_space_wake_registration(
        &self,
        room_id: RoomId,
        account: AccountId,
        device: DeviceId,
        revision: u32,
    ) -> Result<u32, SpaceWakeStoreError> {
        if revision == 0 {
            return Err(SpaceWakeStoreError::InvalidRecord);
        }
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        let key = waker_key(room_id, account, device);
        let (held, cleared) = {
            let table = write.open_table(schema::SPACE_WAKE_REGISTRATIONS)?;
            let held = table
                .get(key.as_slice())?
                .map(|value| decode_registration(value.value()).map(|row| row.revision))
                .transpose()?;
            let cleared = write
                .open_table(schema::SPACE_WAKE_CLEARED_REGISTRATIONS)?
                .get(key.as_slice())?
                .map(|value| decode_cleared(value.value()))
                .transpose()?;
            (held, cleared)
        };
        // M6: the cleared revision is a floor, so a replay below it never revives the row.
        let floor = held.unwrap_or(0).max(cleared.unwrap_or(0));
        if floor >= revision {
            return Ok(floor);
        }
        if held.is_some() {
            write
                .open_table(schema::SPACE_WAKE_REGISTRATIONS)?
                .remove(key.as_slice())?;
            let mut counts = write.open_table(schema::SPACE_WAKE_REGISTRATION_COUNTS)?;
            let count = counts
                .get(room_id.as_bytes().as_slice())?
                .map(|value| decode_count(value.value()))
                .transpose()?
                .unwrap_or(0)
                .saturating_sub(1);
            if count == 0 {
                counts.remove(room_id.as_bytes().as_slice())?;
            } else {
                counts.insert(
                    room_id.as_bytes().as_slice(),
                    count.to_be_bytes().as_slice(),
                )?;
            }
        }
        record_cleared_floor(&write, room_id, key.as_slice(), revision)?;
        write.commit()?;
        Ok(revision)
    }

    /// Every room this waker holds a registration for, ascending. One row per
    /// room in the counter table, never a scan of every registration.
    pub fn space_wake_registration_rooms(&self) -> Result<Vec<RoomId>, SpaceWakeStoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::SPACE_WAKE_REGISTRATION_COUNTS)?;
        let mut rooms = Vec::new();
        for row in table.iter()? {
            let (key, _) = row?;
            let room: &[u8; 32] = key
                .value()
                .try_into()
                .map_err(|_| SpaceWakeStoreError::Corrupt)?;
            rooms.push(RoomId::from_bytes(*room));
            if rooms.len() > MAX_ROUTE_ENTRIES {
                return Err(SpaceWakeStoreError::TooManyRooms);
            }
        }
        Ok(rooms)
    }

    /// Drops every registration this waker holds for `room_id`.
    pub fn clear_space_wake_registrations(
        &self,
        room_id: RoomId,
    ) -> Result<(), SpaceWakeStoreError> {
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        let rows: Vec<(Vec<u8>, Option<u32>)> = {
            let mut table = write.open_table(schema::SPACE_WAKE_REGISTRATIONS)?;
            let prefix = room_id.as_bytes().to_vec();
            let rows = table
                .range(prefix.as_slice()..)?
                .take_while(|row| {
                    row.as_ref()
                        .is_ok_and(|(key, _)| key.value().starts_with(prefix.as_slice()))
                })
                .filter_map(|row| {
                    row.ok().map(|(key, value)| {
                        (
                            key.value().to_vec(),
                            decode_registration(value.value())
                                .ok()
                                .map(|registration| registration.revision),
                        )
                    })
                })
                .collect::<Vec<_>>();
            for (key, _) in &rows {
                table.remove(key.as_slice())?;
            }
            rows
        };
        {
            let mut counts = write.open_table(schema::SPACE_WAKE_REGISTRATION_COUNTS)?;
            counts.remove(room_id.as_bytes().as_slice())?;
        }
        if !rows.is_empty() {
            raise_cleared_floors(&write, room_id, rows)?;
        }
        write.commit()?;
        Ok(())
    }

    /// This account's stable push route tag, once one is chosen.
    pub fn space_wake_route(
        &self,
        account: AccountId,
    ) -> Result<Option<[u8; 8]>, SpaceWakeStoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::SPACE_WAKE_ROUTES)?;
        table
            .get(account.as_bytes().as_slice())?
            .map(|value| decode_route(value.value()))
            .transpose()
    }

    /// Records `candidate` as this account's push route unless one exists.
    pub fn ensure_space_wake_route(
        &self,
        account: AccountId,
        candidate: [u8; 8],
    ) -> Result<[u8; 8], SpaceWakeStoreError> {
        if candidate == [0; 8] {
            return Err(SpaceWakeStoreError::InvalidRecord);
        }
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        let route = {
            let mut table = write.open_table(schema::SPACE_WAKE_ROUTES)?;
            let existing = table
                .get(account.as_bytes().as_slice())?
                .map(|value| decode_route(value.value()))
                .transpose()?;
            match existing {
                Some(route) => route,
                None => {
                    ensure_capacity(table.len()?, MAX_ROUTE_ENTRIES)?;
                    let mut value = Vec::with_capacity(2 + 8);
                    value.extend_from_slice(&VALUE_VERSION.to_be_bytes());
                    value.extend_from_slice(&candidate);
                    table.insert(account.as_bytes().as_slice(), value.as_slice())?;
                    candidate
                }
            }
        };
        write.commit()?;
        Ok(route)
    }
}

fn member_key(account: AccountId, room_id: RoomId) -> Vec<u8> {
    [account.as_bytes().as_slice(), room_id.as_bytes().as_slice()].concat()
}

fn waker_key(room_id: RoomId, account: AccountId, device: DeviceId) -> Vec<u8> {
    [
        room_id.as_bytes().as_slice(),
        account.as_bytes().as_slice(),
        device.as_bytes().as_slice(),
    ]
    .concat()
}

fn waker_key_parts(key: &[u8]) -> Result<(AccountId, DeviceId), SpaceWakeStoreError> {
    let rest = key.get(32..).ok_or(SpaceWakeStoreError::Corrupt)?;
    let (account, device) = rest
        .split_first_chunk::<32>()
        .ok_or(SpaceWakeStoreError::Corrupt)?;
    let device: &[u8; 32] = device
        .try_into()
        .map_err(|_| SpaceWakeStoreError::Corrupt)?;
    Ok((
        AccountId::from_bytes(*account),
        DeviceId::from_bytes(*device),
    ))
}

fn validate_waker_registration(
    room_id: RoomId,
    registration: &SpaceWakeRegistration,
) -> Result<(), SpaceWakeStoreError> {
    let encoded = hub_core::codec::encode_canonical_body(registration)
        .map_err(|_| SpaceWakeStoreError::InvalidRecord)?;
    if encoded.len() > MAX_SPACE_WAKE_REGISTRATION_BYTES
        || registration.room != room_id
        || registration.revision == 0
        || !registration
            .channels
            .as_slice()
            .windows(2)
            .all(|pair| pair[0].channel < pair[1].channel)
    {
        return Err(SpaceWakeStoreError::InvalidRecord);
    }
    Ok(())
}

fn decode_registration(encoded: &[u8]) -> Result<SpaceWakeRegistration, SpaceWakeStoreError> {
    let (version, body) = encoded
        .split_first_chunk::<2>()
        .ok_or(SpaceWakeStoreError::Corrupt)?;
    if u16::from_be_bytes(*version) != VALUE_VERSION {
        return Err(SpaceWakeStoreError::Corrupt);
    }
    let registration: SpaceWakeRegistration =
        postcard::from_bytes(body).map_err(|_| SpaceWakeStoreError::Corrupt)?;
    if registration.revision == 0 {
        return Err(SpaceWakeStoreError::Corrupt);
    }
    Ok(registration)
}

fn decode_value(encoded: &[u8]) -> Result<SpaceWakeMemberRecord, SpaceWakeStoreError> {
    let (version, body) = encoded
        .split_first_chunk::<2>()
        .ok_or(SpaceWakeStoreError::Corrupt)?;
    if u16::from_be_bytes(*version) != VALUE_VERSION {
        return Err(SpaceWakeStoreError::Corrupt);
    }
    let record: SpaceWakeMemberRecord =
        postcard::from_bytes(body).map_err(|_| SpaceWakeStoreError::Corrupt)?;
    record.validate()?;
    Ok(record)
}

fn decode_count(encoded: &[u8]) -> Result<u64, SpaceWakeStoreError> {
    let count: [u8; 8] = encoded
        .try_into()
        .map_err(|_| SpaceWakeStoreError::Corrupt)?;
    Ok(u64::from_be_bytes(count))
}

fn decode_route(encoded: &[u8]) -> Result<[u8; 8], SpaceWakeStoreError> {
    let (version, route) = encoded
        .split_first_chunk::<2>()
        .ok_or(SpaceWakeStoreError::Corrupt)?;
    let route: &[u8; 8] = route.try_into().map_err(|_| SpaceWakeStoreError::Corrupt)?;
    if u16::from_be_bytes(*version) != VALUE_VERSION || *route == [0; 8] {
        return Err(SpaceWakeStoreError::Corrupt);
    }
    Ok(*route)
}

fn decode_cleared(encoded: &[u8]) -> Result<u32, SpaceWakeStoreError> {
    let revision: [u8; 4] = encoded
        .try_into()
        .map_err(|_| SpaceWakeStoreError::Corrupt)?;
    let revision = u32::from_be_bytes(revision);
    if revision == 0 {
        return Err(SpaceWakeStoreError::Corrupt);
    }
    Ok(revision)
}

/// Records `revision` as the cleared floor of one member device, keeping the newest
/// [`MAX_SPACE_WAKE_REGISTRATIONS_PER_ROOM`] floors per room.
fn record_cleared_floor(
    write: &redb::WriteTransaction,
    room_id: RoomId,
    key: &[u8],
    revision: u32,
) -> Result<(), SpaceWakeStoreError> {
    let mut table = write.open_table(schema::SPACE_WAKE_CLEARED_REGISTRATIONS)?;
    if table.get(key)?.is_some() {
        table.insert(key, revision.to_be_bytes().as_slice())?;
        return Ok(());
    }
    let mut counts = write.open_table(schema::SPACE_WAKE_CLEARED_REGISTRATION_COUNTS)?;
    let count = counts
        .get(room_id.as_bytes().as_slice())?
        .map(|value| decode_count(value.value()))
        .transpose()?
        .unwrap_or(0);
    let cap =
        u64::try_from(MAX_SPACE_WAKE_REGISTRATIONS_PER_ROOM).expect("space wake bound fits u64");
    if count >= cap {
        // The bound keeps the newest floors: the lowest one gives way.
        let prefix = room_id.as_bytes().as_slice();
        let mut lowest: Option<(u32, Vec<u8>)> = None;
        for row in table.range(prefix..)? {
            let (row_key, value) = row?;
            if !row_key.value().starts_with(prefix) {
                break;
            }
            let floor = decode_cleared(value.value())?;
            if lowest.as_ref().is_none_or(|(low, _)| floor < *low) {
                lowest = Some((floor, row_key.value().to_vec()));
            }
        }
        if let Some((_, lowest_key)) = lowest {
            table.remove(lowest_key.as_slice())?;
        }
    } else {
        counts.insert(
            room_id.as_bytes().as_slice(),
            count.saturating_add(1).to_be_bytes().as_slice(),
        )?;
    }
    table.insert(key, revision.to_be_bytes().as_slice())?;
    Ok(())
}

/// Records each dropped device's revision as its cleared floor after a whole-room clear,
/// keeping the newest floors up to the per-room bound.
fn raise_cleared_floors(
    write: &redb::WriteTransaction,
    room_id: RoomId,
    rows: Vec<(Vec<u8>, Option<u32>)>,
) -> Result<(), SpaceWakeStoreError> {
    let prefix = room_id.as_bytes().as_slice();
    let mut floors = std::collections::BTreeMap::new();
    {
        let table = write.open_table(schema::SPACE_WAKE_CLEARED_REGISTRATIONS)?;
        for row in table.range(prefix..)? {
            let (key, value) = row?;
            if !key.value().starts_with(prefix) {
                break;
            }
            floors.insert(key.value().to_vec(), decode_cleared(value.value())?);
        }
    }
    for (key, revision) in rows {
        let Some(revision) = revision else {
            continue;
        };
        floors
            .entry(key)
            .and_modify(|floor| *floor = (*floor).max(revision))
            .or_insert(revision);
    }
    while floors.len() > MAX_SPACE_WAKE_REGISTRATIONS_PER_ROOM {
        let Some(lowest) = floors
            .iter()
            .min_by_key(|(_, floor)| **floor)
            .map(|(key, _)| key.clone())
        else {
            break;
        };
        floors.remove(&lowest);
    }
    let mut table = write.open_table(schema::SPACE_WAKE_CLEARED_REGISTRATIONS)?;
    let existing: Vec<Vec<u8>> = table
        .range(prefix..)?
        .take_while(|row| {
            row.as_ref()
                .is_ok_and(|(key, _)| key.value().starts_with(prefix))
        })
        .filter_map(|row| row.ok().map(|(key, _)| key.value().to_vec()))
        .collect();
    for key in existing {
        table.remove(key.as_slice())?;
    }
    for (key, floor) in &floors {
        table.insert(key.as_slice(), floor.to_be_bytes().as_slice())?;
    }
    drop(table);
    let mut counts = write.open_table(schema::SPACE_WAKE_CLEARED_REGISTRATION_COUNTS)?;
    if floors.is_empty() {
        counts.remove(prefix)?;
    } else {
        let count = u64::try_from(floors.len()).unwrap_or(u64::MAX);
        counts.insert(prefix, count.to_be_bytes().as_slice())?;
    }
    Ok(())
}

fn ensure_capacity(count: u64, maximum: usize) -> Result<(), SpaceWakeStoreError> {
    let maximum = u64::try_from(maximum).expect("space wake bound fits u64");
    if count > maximum {
        return Err(SpaceWakeStoreError::Corrupt);
    }
    if count == maximum {
        return Err(SpaceWakeStoreError::QuotaExceeded);
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum SpaceWakeStoreError {
    #[error("space wake member record is invalid")]
    InvalidRecord,
    #[error("space wake member table is full")]
    QuotaExceeded,
    #[error("space wake waker room list is past its bound")]
    TooManyRooms,
    #[error("space wake member record is corrupt")]
    Corrupt,
    #[error(transparent)]
    Store(#[from] StoreError),
}

store_error_from_redb!(SpaceWakeStoreError);

#[cfg(test)]
mod tests {
    use super::*;

    fn account() -> AccountId {
        AccountId::from_bytes([1; 32])
    }

    fn record(route: [u8; 8]) -> SpaceWakeMemberRecord {
        SpaceWakeMemberRecord {
            route,
            revision: 3,
            level: 2,
            channels: vec![SpaceWakeChannelChoice {
                channel: RoomChannelId::from_bytes([2; 32]),
                all: true,
            }],
            wakers: vec![SpaceWakeWakerRecord {
                endpoint: [3; 32],
                allocation: AllocationId::from_bytes([4; 32]),
                grant_id: GrantId::from_bytes([5; 16]),
                not_after_ms: 1_900_000_000_000,
                mailbox_endpoint: [6; 32],
                relay_hint: vec![b'r'; 8],
                last_seen_ms: 1_800_000_000_000,
                revision: 3,
                active: true,
            }],
            registrations: vec![SpaceWakeRegistrationRecord {
                endpoint: [3; 32],
                account: account(),
                device: [8; 32],
                encryption_key: [9; 32],
                revision: 3,
                issued_at_ms: 1_800_000_000_000,
            }],
        }
    }

    #[test]
    fn member_state_and_route_survive_restart_and_delete() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let room = RoomId::from_bytes([6; 32]);
        assert_eq!(store.space_wake_member(account(), room).unwrap(), None);
        assert_eq!(store.space_wake_route(account()).unwrap(), None);

        assert_eq!(
            store.ensure_space_wake_route(account(), [7; 8]).unwrap(),
            [7; 8]
        );
        // A second candidate never replaces the first.
        assert_eq!(
            store.ensure_space_wake_route(account(), [8; 8]).unwrap(),
            [7; 8]
        );
        let value = record([7; 8]);
        store
            .set_space_wake_member(account(), room, &value)
            .unwrap();
        assert_eq!(
            store.space_wake_member_rooms(account()).unwrap(),
            vec![room]
        );
        drop(store);

        let reopened = Store::open(Some(directory.path())).unwrap();
        assert_eq!(
            reopened.space_wake_member(account(), room).unwrap(),
            Some(value)
        );
        assert_eq!(reopened.space_wake_route(account()).unwrap(), Some([7; 8]));
        reopened.delete_space_wake_member(account(), room).unwrap();
        assert_eq!(reopened.space_wake_member(account(), room).unwrap(), None);
    }

    fn waker_registration(revision: u32) -> SpaceWakeRegistration {
        use hub_core::{bounded::BoundedBytes, bounded::BoundedVec, wire::WireVersion};
        SpaceWakeRegistration {
            version: WireVersion::new(),
            room: RoomId::from_bytes([6; 32]),
            stores: BoundedVec::new(vec![hub_core::space_wake::SpaceWakeStore {
                mailbox: hub_core::space_wake::SpaceWakeMailboxRoute {
                    store: hub_core::mailbox::ids::StoreId::from_bytes([10; 16]),
                    endpoint: [11; 32],
                    relay_hint: BoundedBytes::new(Vec::new()).unwrap(),
                },
                grant_id: GrantId::from_bytes([12; 16]),
                slot: hub_core::mailbox::ids::SlotId::from_bytes([13; 16]),
            }])
            .unwrap(),
            level: hub_core::space_wake::SpaceWakeLevel::MENTIONS,
            channels: BoundedVec::new(Vec::new()).unwrap(),
            revision,
            issued_at_ms: 1_800_000_000_000,
            not_after_ms: 1_802_592_000_000,
            ext: Default::default(),
        }
    }

    #[test]
    fn waker_registrations_follow_the_newest_revision_and_clear() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let room = RoomId::from_bytes([6; 32]);
        let account = AccountId::from_bytes([7; 32]);
        let device = DeviceId::from_bytes([8; 32]);
        assert_eq!(
            store
                .space_wake_registration(room, account, device)
                .unwrap(),
            None
        );
        assert_eq!(
            store
                .set_space_wake_registration(room, account, device, &waker_registration(2))
                .unwrap(),
            2
        );
        assert_eq!(
            store
                .space_wake_registration(room, account, device)
                .unwrap(),
            Some(waker_registration(2))
        );
        assert_eq!(store.space_wake_registration_rooms().unwrap(), vec![room]);
        assert_eq!(store.space_wake_registrations(room).unwrap().len(), 1);
        // A lower revision replaces nothing; an equal one is idempotent.
        assert_eq!(
            store
                .set_space_wake_registration(room, account, device, &waker_registration(1))
                .unwrap(),
            2
        );
        assert_eq!(
            store
                .set_space_wake_registration(room, account, device, &waker_registration(2))
                .unwrap(),
            2
        );
        // A clear at the held revision changes nothing; a newer one removes.
        assert_eq!(
            store
                .clear_space_wake_registration(room, account, device, 2)
                .unwrap(),
            2
        );
        assert_eq!(
            store
                .space_wake_registration(room, account, device)
                .unwrap(),
            Some(waker_registration(2))
        );
        assert_eq!(
            store
                .clear_space_wake_registration(room, account, device, 3)
                .unwrap(),
            3
        );
        assert_eq!(
            store
                .space_wake_registration(room, account, device)
                .unwrap(),
            None
        );
        assert!(store.space_wake_registration_rooms().unwrap().is_empty());
    }

    /// M6: after a clear, a replayed older registration must not revive the row.
    #[test]
    fn a_cleared_registration_refuses_a_replayed_older_one() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let room = RoomId::from_bytes([6; 32]);
        let account = AccountId::from_bytes([7; 32]);
        let device = DeviceId::from_bytes([8; 32]);
        assert_eq!(
            store
                .set_space_wake_registration(room, account, device, &waker_registration(4))
                .unwrap(),
            4
        );
        assert_eq!(
            store
                .clear_space_wake_registration(room, account, device, 5)
                .unwrap(),
            5
        );
        assert_eq!(
            store
                .space_wake_registration(room, account, device)
                .unwrap(),
            None
        );
        // A delayed or replayed registration at the cleared revision changes nothing.
        assert_eq!(
            store
                .set_space_wake_registration(room, account, device, &waker_registration(4))
                .unwrap(),
            5
        );
        assert_eq!(
            store
                .space_wake_registration(room, account, device)
                .unwrap(),
            None
        );
        // A newer registration still returns.
        assert_eq!(
            store
                .set_space_wake_registration(room, account, device, &waker_registration(6))
                .unwrap(),
            6
        );
        assert_eq!(
            store
                .space_wake_registration(room, account, device)
                .unwrap(),
            Some(waker_registration(6))
        );
    }

    /// M6: a whole-room clear keeps each dropped device's revision floor, and a clear before
    /// any set records one too.
    #[test]
    fn a_room_clear_and_a_clear_before_set_refuse_replayed_registrations() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let room = RoomId::from_bytes([6; 32]);
        let account = AccountId::from_bytes([7; 32]);
        let device = DeviceId::from_bytes([8; 32]);
        let other = DeviceId::from_bytes([9; 32]);
        assert_eq!(
            store
                .set_space_wake_registration(room, account, device, &waker_registration(4))
                .unwrap(),
            4
        );
        store.clear_space_wake_registrations(room).unwrap();
        assert!(store.space_wake_registrations(room).unwrap().is_empty());
        assert_eq!(
            store
                .set_space_wake_registration(room, account, device, &waker_registration(4))
                .unwrap(),
            4
        );
        assert_eq!(
            store
                .space_wake_registration(room, account, device)
                .unwrap(),
            None
        );
        // A clear that arrives before any set is a floor for the next registrations.
        assert_eq!(
            store
                .clear_space_wake_registration(room, account, other, 7)
                .unwrap(),
            7
        );
        assert_eq!(
            store
                .set_space_wake_registration(room, account, other, &waker_registration(6))
                .unwrap(),
            7
        );
        assert_eq!(
            store.space_wake_registration(room, account, other).unwrap(),
            None
        );
        assert_eq!(
            store
                .set_space_wake_registration(room, account, other, &waker_registration(8))
                .unwrap(),
            8
        );
        assert_eq!(
            store.space_wake_registration(room, account, other).unwrap(),
            Some(waker_registration(8))
        );
    }

    /// The member cap is one account's, not the device's: a filled account never refuses
    /// another account's first Space, and its own existing row can still change.
    #[test]
    fn space_wake_members_are_capped_per_account() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let filled = AccountId::from_bytes([2; 32]);
        let other = AccountId::from_bytes([3; 32]);
        let write = store.database().begin_write().unwrap();
        {
            let mut table = write.open_table(schema::SPACE_WAKE_MEMBERS).unwrap();
            for index in 0..MAX_SPACE_WAKE_MEMBERS {
                let mut room = [0_u8; 32];
                room[..8].copy_from_slice(&(index as u64).to_be_bytes());
                room[31] = 1;
                let key = [filled.as_bytes().as_slice(), room.as_slice()].concat();
                table.insert(key.as_slice(), b"filler".as_slice()).unwrap();
            }
        }
        write.commit().unwrap();

        let new_room = RoomId::from_bytes([0xaa; 32]);
        assert!(matches!(
            store.set_space_wake_member(filled, new_room, &record([7; 8])),
            Err(SpaceWakeStoreError::QuotaExceeded)
        ));
        assert!(
            store
                .set_space_wake_member(other, new_room, &record([7; 8]))
                .is_ok(),
            "another account's rows are not this account's cap"
        );
        let held_room = RoomId::from_bytes([0; 32]);
        let mut held_room_bytes = *held_room.as_bytes();
        held_room_bytes[31] = 1;
        assert!(
            store
                .set_space_wake_member(
                    filled,
                    RoomId::from_bytes(held_room_bytes),
                    &record([7; 8]),
                )
                .is_ok(),
            "an existing row may change at the cap"
        );
    }

    /// A waker serving more rooms than the list bound reports a dedicated bound, never damage.
    #[test]
    fn a_waker_room_list_past_its_bound_is_a_dedicated_error() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let write = store.database().begin_write().unwrap();
        {
            let mut table = write
                .open_table(schema::SPACE_WAKE_REGISTRATION_COUNTS)
                .unwrap();
            for index in 0..=MAX_ROUTE_ENTRIES {
                let mut room = [0_u8; 32];
                room[..8].copy_from_slice(&(index as u64).to_be_bytes());
                table
                    .insert(room.as_slice(), 1_u64.to_be_bytes().as_slice())
                    .unwrap();
            }
        }
        write.commit().unwrap();
        assert!(matches!(
            store.space_wake_registration_rooms(),
            Err(SpaceWakeStoreError::TooManyRooms)
        ));
    }

    #[test]
    fn an_invalid_record_and_a_zero_route_are_refused() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let room = RoomId::from_bytes([9; 32]);
        let mut value = record([7; 8]);
        value.channels.push(value.channels[0]);
        assert!(matches!(
            store.set_space_wake_member(account(), room, &value),
            Err(SpaceWakeStoreError::InvalidRecord)
        ));
        let mut value = record([0; 8]);
        value.route = [0; 8];
        assert!(matches!(
            store.set_space_wake_member(account(), room, &value),
            Err(SpaceWakeStoreError::InvalidRecord)
        ));
        assert!(matches!(
            store.ensure_space_wake_route(account(), [0; 8]),
            Err(SpaceWakeStoreError::InvalidRecord)
        ));
    }
}
