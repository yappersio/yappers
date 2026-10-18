//! Key bundle storage (P-KEY-BUNDLE section 3, schema 89): this device's own
//! parts of the bundles its key lines rotate with, and the whole bundles it
//! holds as their sealer or a custodian.
//!
//! - **Own parts** (`room_scoped_key_parts`), by room, line and epoch: the
//!   compact grant group that seals the epoch's key to this device, with the
//!   bundle hash and the sealer it came from -- under 1 KB per rotation. The
//!   caller checked the part against the epoch's signed announcement before
//!   putting it; this table only keeps it. Its key opens at once from here,
//!   without the bundle.
//! - **Custodial bundles** (`room_scoped_key_bundles`): a bundle's header and
//!   chunks, by its hash and part index (0 the header, `i + 1` chunk `i`),
//!   which any member may fetch from this device, and by room and line the
//!   bundles held for the line, of which this device keeps the
//!   [`HELD_BUNDLES_PER_LINE`] newest.
//!
//! Both are this device's alone and never travel but as the parts a reader
//! asks for. A delete waits for the disk; a put rides the next durable
//! commit, since a lost part or bundle is fetched again.

use hub_core::{
    channel_epoch_key_grant::{CompactKeyGrantGroup, KeyGrantor},
    ids::{AccountId, ChannelKeyEpochId, DeviceId, ManifestId, RoomChannelId, RoomId},
    key_bundle::{KeyBundle, derive_key_bundle_hash},
};
use redb::{ReadableDatabase, ReadableTable};
use serde::{Deserialize, Serialize};

use crate::{Store, StoreError, schema};

const VALUE_VERSION: u16 = 1;
/// room(32) ++ line(32) ++ epoch(32).
const PART_KEY_BYTES: usize = 32 + 32 + 32;
/// The bundle rows a hash names: kind byte ++ hash(32) ++ part index(2).
const BUNDLE_PART_KEY_BYTES: usize = 1 + 32 + 2;
/// The line rows: kind byte ++ room(32) ++ line(32) ++ hash(32).
const BUNDLE_LINE_KEY_BYTES: usize = 1 + 32 + 32 + 32;
const BUNDLE_PART_KIND: u8 = 0;
const BUNDLE_LINE_KIND: u8 = 1;

/// How many whole bundles of one line this device keeps as a custodian
/// (P-KEY-BUNDLE D1): the newest two.
pub const HELD_BUNDLES_PER_LINE: usize = 2;

/// This device's part of one epoch's key bundle: the group that seals the
/// epoch's key to it, the sealer, and the bundle it came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomScopedKeyPart {
    pub bundle_hash: [u8; 32],
    pub grantor: KeyGrantor,
    pub group: CompactKeyGrantGroup,
}

#[derive(Serialize, Deserialize)]
struct StoredKeyPart {
    version: u16,
    bundle_hash: [u8; 32],
    grantor_account_id: AccountId,
    grantor_device_id: DeviceId,
    grantor_device_generation: u32,
    grantor_manifest_id: ManifestId,
    group: CompactKeyGrantGroup,
}

fn part_key(
    room_id: RoomId,
    line_id: RoomChannelId,
    epoch_id: ChannelKeyEpochId,
) -> [u8; PART_KEY_BYTES] {
    let mut key = [0_u8; PART_KEY_BYTES];
    key[..32].copy_from_slice(room_id.as_bytes());
    key[32..64].copy_from_slice(line_id.as_bytes());
    key[64..].copy_from_slice(epoch_id.as_bytes());
    key
}

fn bundle_part_key(hash: &[u8; 32], index: u16) -> [u8; BUNDLE_PART_KEY_BYTES] {
    let mut key = [0_u8; BUNDLE_PART_KEY_BYTES];
    key[0] = BUNDLE_PART_KIND;
    key[1..33].copy_from_slice(hash);
    key[33..].copy_from_slice(&index.to_be_bytes());
    key
}

fn bundle_line_key(
    room_id: RoomId,
    line_id: RoomChannelId,
    hash: &[u8; 32],
) -> [u8; BUNDLE_LINE_KEY_BYTES] {
    let mut key = [0_u8; BUNDLE_LINE_KEY_BYTES];
    key[0] = BUNDLE_LINE_KIND;
    key[1..33].copy_from_slice(room_id.as_bytes());
    key[33..65].copy_from_slice(line_id.as_bytes());
    key[65..].copy_from_slice(hash);
    key
}

fn encode_part(part: &RoomScopedKeyPart) -> Result<Vec<u8>, RoomScopedKeyBundleError> {
    part.group
        .validate_shape()
        .map_err(|_| RoomScopedKeyBundleError::InvalidPart)?;
    let stored = StoredKeyPart {
        version: VALUE_VERSION,
        bundle_hash: part.bundle_hash,
        grantor_account_id: part.grantor.account_id,
        grantor_device_id: part.grantor.device_id,
        grantor_device_generation: part.grantor.device_generation,
        grantor_manifest_id: part.grantor.manifest_id,
        group: part.group.clone(),
    };
    postcard::to_allocvec(&stored).map_err(|_| RoomScopedKeyBundleError::InvalidPart)
}

fn decode_part(bytes: &[u8]) -> Result<RoomScopedKeyPart, RoomScopedKeyBundleError> {
    let stored: StoredKeyPart =
        postcard::from_bytes(bytes).map_err(|_| RoomScopedKeyBundleError::Corrupt)?;
    if stored.version != VALUE_VERSION || stored.group.validate_shape().is_err() {
        return Err(RoomScopedKeyBundleError::Corrupt);
    }
    Ok(RoomScopedKeyPart {
        bundle_hash: stored.bundle_hash,
        grantor: KeyGrantor {
            account_id: stored.grantor_account_id,
            device_id: stored.grantor_device_id,
            device_generation: stored.grantor_device_generation,
            manifest_id: stored.grantor_manifest_id,
        },
        group: stored.group,
    })
}

impl Store {
    /// Keeps `part`, this device's part of `epoch_id`'s bundle on `line_id`
    /// of `room_id`, replacing one held for the epoch. The caller checked it
    /// against the epoch's announcement.
    pub fn put_room_scoped_key_part(
        &self,
        room_id: RoomId,
        line_id: RoomChannelId,
        epoch_id: ChannelKeyEpochId,
        part: &RoomScopedKeyPart,
    ) -> Result<(), RoomScopedKeyBundleError> {
        let value = encode_part(part)?;
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::None)
            .map_err(StoreError::from)?;
        {
            let mut table = write
                .open_table(schema::ROOM_SCOPED_KEY_PARTS)
                .map_err(StoreError::from)?;
            table
                .insert(
                    part_key(room_id, line_id, epoch_id).as_slice(),
                    value.as_slice(),
                )
                .map_err(StoreError::from)?;
        }
        write.commit().map_err(StoreError::from)?;
        Ok(())
    }

    /// This device's part of `epoch_id`'s bundle on `line_id` of `room_id`,
    /// if it holds one.
    pub fn room_scoped_key_part(
        &self,
        room_id: RoomId,
        line_id: RoomChannelId,
        epoch_id: ChannelKeyEpochId,
    ) -> Result<Option<RoomScopedKeyPart>, RoomScopedKeyBundleError> {
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let table = read
            .open_table(schema::ROOM_SCOPED_KEY_PARTS)
            .map_err(StoreError::from)?;
        table
            .get(part_key(room_id, line_id, epoch_id).as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_part(value.value()))
            .transpose()
    }

    /// Drops this device's part of `epoch_id`'s bundle on `line_id` of
    /// `room_id`: one the line's history chain covers, past its grace period.
    pub fn delete_room_scoped_key_part(
        &self,
        room_id: RoomId,
        line_id: RoomChannelId,
        epoch_id: ChannelKeyEpochId,
    ) -> Result<(), RoomScopedKeyBundleError> {
        let write = self.begin_durable_write()?;
        {
            let mut table = write
                .open_table(schema::ROOM_SCOPED_KEY_PARTS)
                .map_err(StoreError::from)?;
            table
                .remove(part_key(room_id, line_id, epoch_id).as_slice())
                .map_err(StoreError::from)?;
        }
        self.commit_durable(write)?;
        Ok(())
    }

    /// Holds `bundle`, the newest of `line_id` on `room_id`, as its sealer or
    /// a custodian, and drops the line's older bundles beyond the newest
    /// [`HELD_BUNDLES_PER_LINE`]. `held_at` orders the line's bundles: the
    /// sequence this device holds them in, larger for a later one.
    pub fn put_room_scoped_key_bundle(
        &self,
        room_id: RoomId,
        line_id: RoomChannelId,
        bundle: &KeyBundle,
        held_at: u64,
    ) -> Result<(), RoomScopedKeyBundleError> {
        let hash = derive_key_bundle_hash(&bundle.header_bytes);
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::None)
            .map_err(StoreError::from)?;
        {
            let mut table = write
                .open_table(schema::ROOM_SCOPED_KEY_BUNDLES)
                .map_err(StoreError::from)?;
            let parts = std::iter::once(&bundle.header_bytes).chain(&bundle.chunks);
            for (index, part) in parts.enumerate() {
                let index =
                    u16::try_from(index).map_err(|_| RoomScopedKeyBundleError::InvalidPart)?;
                table
                    .insert(bundle_part_key(&hash, index).as_slice(), part.as_slice())
                    .map_err(StoreError::from)?;
            }
            table
                .insert(
                    bundle_line_key(room_id, line_id, &hash).as_slice(),
                    held_at.to_be_bytes().as_slice(),
                )
                .map_err(StoreError::from)?;
            let mut held = line_bundles(&table, room_id, line_id)?;
            held.sort_by_key(|(_, held_at)| std::cmp::Reverse(*held_at));
            for (stale, _) in held.into_iter().skip(HELD_BUNDLES_PER_LINE) {
                table
                    .remove(bundle_line_key(room_id, line_id, &stale).as_slice())
                    .map_err(StoreError::from)?;
                let first = bundle_part_key(&stale, 0);
                let last = bundle_part_key(&stale, u16::MAX);
                table
                    .retain_in(first.as_slice()..=last.as_slice(), |_, _| false)
                    .map_err(StoreError::from)?;
            }
        }
        write.commit().map_err(StoreError::from)?;
        Ok(())
    }

    /// Drops every key part and held bundle of `room_id`: what this device keeps of a Space it
    /// left (code review store-room-scoped #3). A rejoin receives them again from members.
    /// Returns how many key parts and bundles went.
    pub fn clear_room_scoped_key_material(
        &self,
        room_id: RoomId,
    ) -> Result<usize, RoomScopedKeyBundleError> {
        let write = self.begin_durable_write()?;
        let mut cleared = 0;
        {
            let mut parts = write
                .open_table(schema::ROOM_SCOPED_KEY_PARTS)
                .map_err(StoreError::from)?;
            let mut first = [0_u8; PART_KEY_BYTES];
            first[..32].copy_from_slice(room_id.as_bytes());
            let mut last = [0xff_u8; PART_KEY_BYTES];
            last[..32].copy_from_slice(room_id.as_bytes());
            parts
                .retain_in(first.as_slice()..=last.as_slice(), |_, _| {
                    cleared += 1;
                    false
                })
                .map_err(StoreError::from)?;
            let mut bundles = write
                .open_table(schema::ROOM_SCOPED_KEY_BUNDLES)
                .map_err(StoreError::from)?;
            let mut first = [0_u8; BUNDLE_LINE_KEY_BYTES];
            first[0] = BUNDLE_LINE_KIND;
            first[1..33].copy_from_slice(room_id.as_bytes());
            let mut last = [0xff_u8; BUNDLE_LINE_KEY_BYTES];
            last[0] = BUNDLE_LINE_KIND;
            last[1..33].copy_from_slice(room_id.as_bytes());
            let mut hashes = Vec::new();
            bundles
                .retain_in(first.as_slice()..=last.as_slice(), |key, _| {
                    if let Ok(hash) = <[u8; 32]>::try_from(&key[65..]) {
                        hashes.push(hash);
                    }
                    false
                })
                .map_err(StoreError::from)?;
            for hash in &hashes {
                let first = bundle_part_key(hash, 0);
                let last = bundle_part_key(hash, u16::MAX);
                bundles
                    .retain_in(first.as_slice()..=last.as_slice(), |_, _| false)
                    .map_err(StoreError::from)?;
            }
            cleared += hashes.len();
        }
        self.commit_durable(write)?;
        Ok(cleared)
    }

    /// Part `index` of the bundle `hash` names, as held: 0 its header, `i + 1`
    /// its chunk `i`. What this device serves a reader that asks.
    pub fn room_scoped_key_bundle_part(
        &self,
        hash: &[u8; 32],
        index: u16,
    ) -> Result<Option<Vec<u8>>, RoomScopedKeyBundleError> {
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let table = read
            .open_table(schema::ROOM_SCOPED_KEY_BUNDLES)
            .map_err(StoreError::from)?;
        Ok(table
            .get(bundle_part_key(hash, index).as_slice())
            .map_err(StoreError::from)?
            .map(|value| value.value().to_vec()))
    }

    /// The hashes of the bundles of `line_id` on `room_id` this device holds,
    /// newest first.
    pub fn room_scoped_key_bundles_of_line(
        &self,
        room_id: RoomId,
        line_id: RoomChannelId,
    ) -> Result<Vec<[u8; 32]>, RoomScopedKeyBundleError> {
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let table = read
            .open_table(schema::ROOM_SCOPED_KEY_BUNDLES)
            .map_err(StoreError::from)?;
        let mut held = line_bundles(&table, room_id, line_id)?;
        held.sort_by_key(|(_, held_at)| std::cmp::Reverse(*held_at));
        Ok(held.into_iter().map(|(hash, _)| hash).collect())
    }
}

/// Each bundle of `line_id` on `room_id` held in `table`, with its sequence.
fn line_bundles(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    room_id: RoomId,
    line_id: RoomChannelId,
) -> Result<Vec<([u8; 32], u64)>, RoomScopedKeyBundleError> {
    let first = bundle_line_key(room_id, line_id, &[0; 32]);
    let last = bundle_line_key(room_id, line_id, &[0xff; 32]);
    let mut held = Vec::new();
    for row in table
        .range(first.as_slice()..=last.as_slice())
        .map_err(StoreError::from)?
    {
        let (key, value) = row.map_err(StoreError::from)?;
        let hash: [u8; 32] = key.value()[65..]
            .try_into()
            .map_err(|_| RoomScopedKeyBundleError::Corrupt)?;
        let held_at: [u8; 8] = value
            .value()
            .try_into()
            .map_err(|_| RoomScopedKeyBundleError::Corrupt)?;
        held.push((hash, u64::from_be_bytes(held_at)));
    }
    Ok(held)
}

#[derive(Debug, thiserror::Error)]
pub enum RoomScopedKeyBundleError {
    #[error("room-scoped key part is malformed")]
    InvalidPart,
    #[error("room-scoped key bundle storage is corrupt")]
    Corrupt,
    #[error(transparent)]
    Store(#[from] StoreError),
}

#[cfg(test)]
mod tests {
    use hub_core::{
        channel_epoch_key_grant::CompactKeyGrantDevice,
        ids::{ManifestId, RoomOperationId},
        key_bundle::{KeyBundleEntry, KeyBundleIdentity},
        wire::{ContentKeyCiphertext, HpkeEncapsulation},
    };

    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        (directory, store)
    }

    fn grantor() -> KeyGrantor {
        KeyGrantor {
            account_id: AccountId::from_bytes([3; 32]),
            device_id: DeviceId::from_bytes([4; 32]),
            device_generation: 1,
            manifest_id: ManifestId::from_bytes([5; 32]),
        }
    }

    fn device(byte: u8) -> CompactKeyGrantDevice {
        CompactKeyGrantDevice {
            device_id: DeviceId::from_bytes([byte; 32]),
            device_generation: 1,
            hpke_enc: HpkeEncapsulation::from_bytes([44; 32]),
            wrapped_key: ContentKeyCiphertext::from_bytes([45; 48]),
            wrapped_history_key: None,
        }
    }

    fn bundle(epoch: u8) -> KeyBundle {
        let entries = (1..=3_u8)
            .map(|byte| KeyBundleEntry {
                target_account_id: AccountId::from_bytes([byte; 32]),
                recipient_membership_operation_id: RoomOperationId::from_bytes([20; 32]),
                target_manifest_id: ManifestId::from_bytes([21; 32]),
                device: device(byte),
            })
            .collect();
        let identity = KeyBundleIdentity {
            room_id: RoomId::from_bytes([1; 32]),
            line_id: RoomChannelId::from_bytes([2; 32]),
            epoch_id: ChannelKeyEpochId::from_bytes([epoch; 32]),
            sealer: grantor(),
        };
        KeyBundle::assemble(identity, entries).unwrap()
    }

    #[test]
    fn an_own_part_round_trips_and_is_dropped() {
        let (_directory, store) = store();
        let room = RoomId::from_bytes([1; 32]);
        let line = RoomChannelId::from_bytes([2; 32]);
        let epoch = ChannelKeyEpochId::from_bytes([3; 32]);
        let part = RoomScopedKeyPart {
            bundle_hash: [9; 32],
            grantor: grantor(),
            group: CompactKeyGrantGroup {
                target_account_id: AccountId::from_bytes([6; 32]),
                recipient_membership_operation_id: RoomOperationId::from_bytes([7; 32]),
                target_manifest_id: ManifestId::from_bytes([8; 32]),
                devices: vec![device(10)].try_into().unwrap(),
            },
        };
        assert_eq!(store.room_scoped_key_part(room, line, epoch).unwrap(), None);
        store
            .put_room_scoped_key_part(room, line, epoch, &part)
            .unwrap();
        assert_eq!(
            store.room_scoped_key_part(room, line, epoch).unwrap(),
            Some(part)
        );
        store
            .delete_room_scoped_key_part(room, line, epoch)
            .unwrap();
        assert_eq!(store.room_scoped_key_part(room, line, epoch).unwrap(), None);
    }

    /// A custodian serves every part of the bundles it holds and keeps the
    /// two newest of a line.
    #[test]
    fn a_custodian_serves_parts_and_keeps_the_two_newest_bundles_of_a_line() {
        let (_directory, store) = store();
        let room = RoomId::from_bytes([1; 32]);
        let line = RoomChannelId::from_bytes([2; 32]);
        let bundles: Vec<KeyBundle> = (10..13).map(bundle).collect();
        let hashes: Vec<[u8; 32]> = bundles
            .iter()
            .map(|bundle| derive_key_bundle_hash(&bundle.header_bytes))
            .collect();
        for (held_at, bundle) in bundles.iter().enumerate() {
            store
                .put_room_scoped_key_bundle(room, line, bundle, held_at as u64)
                .unwrap();
        }
        assert_eq!(
            store.room_scoped_key_bundles_of_line(room, line).unwrap(),
            vec![hashes[2], hashes[1]]
        );
        let newest = &bundles[2];
        assert_eq!(
            store.room_scoped_key_bundle_part(&hashes[2], 0).unwrap(),
            Some(newest.header_bytes.clone())
        );
        assert_eq!(
            store.room_scoped_key_bundle_part(&hashes[2], 1).unwrap(),
            Some(newest.chunks[0].clone())
        );
        assert_eq!(
            store.room_scoped_key_bundle_part(&hashes[2], 2).unwrap(),
            None
        );
        assert_eq!(
            store.room_scoped_key_bundle_part(&hashes[0], 0).unwrap(),
            None
        );
        assert_eq!(
            store.room_scoped_key_bundle_part(&hashes[0], 1).unwrap(),
            None
        );
    }
}
