//! Device-local member state for Space push (#170): which wakers this device
//! granted, their stable WAKE grant ids and revisions, the registration
//! revision it last sent, and the one random push route tag the Space
//! registration names. None of it travels as a Space record; only the member
//! device and its own data directory hold it.

use hub_core::{
    ids::{AccountId, RoomChannelId, RoomId},
    mailbox::ids::{AllocationId, GrantId},
};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};
use serde::{Deserialize, Serialize};

use crate::{Store, StoreError, schema};

const VALUE_VERSION: u16 = 1;
/// A defensive per-device cap: four times the Spaces one account's directory
/// may list at once, like [`crate::MAX_ROOM_SCOPED_ROOM_ORIGINS`].
pub const MAX_SPACE_WAKE_MEMBERS: usize = 4 * hub_core::limits::SPACE_DIRECTORY_ROOMS;
const MAX_ROUTE_ENTRIES: usize = MAX_SPACE_WAKE_MEMBERS;
/// The largest persistent member record one room may carry.
pub const MAX_SPACE_WAKE_MEMBER_BYTES: usize = 8 * 1024;
const MAX_WAKERS: usize = 4;
const MAX_REGISTRATIONS: usize = 2;
const MAX_CHANNELS: usize = hub_core::space_wake::SPACE_WAKE_CHANNELS;

/// One channel's local notification choice, as last sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceWakeChannelChoice {
    pub channel: RoomChannelId,
    pub all: bool,
}

/// One WAKE grant this device installed for one waker at one mailbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceWakeWakerRecord {
    pub endpoint: [u8; 32],
    pub allocation: AllocationId,
    pub grant_id: GrantId,
    pub grant_revision: u32,
    pub not_after_ms: u64,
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
                    || waker.grant_revision == 0
                    || waker.not_after_ms == 0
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
                ensure_capacity(table.len()?, MAX_SPACE_WAKE_MEMBERS)?;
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
                grant_revision: 1,
                not_after_ms: 1_900_000_000_000,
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
