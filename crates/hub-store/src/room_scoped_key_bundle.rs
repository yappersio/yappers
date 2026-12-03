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
//! asks for. An own part and a bundle's staged parts wait for the disk:
//! custodians keep only a line's [`HELD_BUNDLES_PER_LINE`] newest bundles, so
//! a part a crash lost could not always be fetched again. A rotation lists its
//! bundle in its commit's own write; parts no line lists are reclaimed at open.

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
/// held_at ++ received sequence ++ bundle bytes.
const BUNDLE_LINE_VALUE_BYTES: usize = 8 + 8 + 8;
const BUNDLE_PART_KIND: u8 = 0;
const BUNDLE_LINE_KIND: u8 = 1;

/// How many whole bundles of one line this device keeps as a custodian
/// (P-KEY-BUNDLE D1): the newest two.
pub const HELD_BUNDLES_PER_LINE: usize = 2;

/// A real key bundle costs about 140 bytes per member device at the design
/// point (five devices per account, no history key): the measured 5,000-member
/// bundle is 3,376,789 bytes for 25,000 devices, or 135 bytes each.
pub const HELD_BUNDLE_BYTES_PER_MEMBER_DEVICE: u64 = 140;

/// The most a legitimate bundle can cost per member device: a full chunk is
/// 33,699 bytes for 128 devices (263 bytes each), plus its header share. A
/// bundle above this is not justified by the line's members and is refused.
///
/// bound: live -- per live member device; freed when the device leaves.
pub const MAX_HELD_BUNDLE_BYTES_PER_MEMBER_DEVICE: u64 = 320;

/// The bytes one holder may keep for a Space, from the Space's own member
/// count: two full-Space bundles' worth (the current and the previous epoch).
/// A manager cannot multiply this by creating channels: the same budget bounds
/// every line of the Space together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeldBundleBudget {
    /// The line's current member accounts times the per-account device cap.
    pub line_devices: usize,
    /// The Space's current member accounts times the per-account device cap.
    pub space_devices: usize,
}

impl HeldBundleBudget {
    /// The most one bundle of the line may hold.
    #[must_use]
    pub fn max_bundle_bytes(self) -> u64 {
        u64::try_from(self.line_devices)
            .unwrap_or(u64::MAX)
            .saturating_mul(MAX_HELD_BUNDLE_BYTES_PER_MEMBER_DEVICE)
    }

    /// The most all of the Space's held bundles may hold together.
    #[must_use]
    pub fn max_space_bytes(self) -> u64 {
        u64::try_from(self.space_devices)
            .unwrap_or(u64::MAX)
            .saturating_mul(HELD_BUNDLE_BYTES_PER_MEMBER_DEVICE)
            .saturating_mul(HELD_BUNDLES_PER_LINE as u64)
    }
}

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

fn encode_line_value(held_at: u64, received: u64, bytes: u64) -> [u8; BUNDLE_LINE_VALUE_BYTES] {
    let mut value = [0_u8; BUNDLE_LINE_VALUE_BYTES];
    value[..8].copy_from_slice(&held_at.to_be_bytes());
    value[8..16].copy_from_slice(&received.to_be_bytes());
    value[16..].copy_from_slice(&bytes.to_be_bytes());
    value
}

fn decode_line_value(value: &[u8]) -> Result<(u64, u64, u64), RoomScopedKeyBundleError> {
    let held_at: [u8; 8] = value
        .get(..8)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or(RoomScopedKeyBundleError::Corrupt)?;
    let received: [u8; 8] = value
        .get(8..16)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or(RoomScopedKeyBundleError::Corrupt)?;
    let bytes: [u8; 8] = value
        .get(16..)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or(RoomScopedKeyBundleError::Corrupt)?;
    Ok((
        u64::from_be_bytes(held_at),
        u64::from_be_bytes(received),
        u64::from_be_bytes(bytes),
    ))
}

fn bundle_bytes(bundle: &KeyBundle) -> u64 {
    bundle
        .chunks
        .iter()
        .fold(bundle.header_bytes.len() as u64, |total, chunk| {
            total.saturating_add(chunk.len() as u64)
        })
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
        // On disk before the caller opens the epoch with it: custodians keep only a line's
        // newest bundles, so a part a crash lost could not always be fetched again.
        let write = self.begin_durable_write()?;
        {
            let mut table = write.open_table(schema::ROOM_SCOPED_KEY_PARTS)?;
            table.insert(
                part_key(room_id, line_id, epoch_id).as_slice(),
                value.as_slice(),
            )?;
        }
        self.commit_durable(write)?;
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
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_KEY_PARTS)?;
        table
            .get(part_key(room_id, line_id, epoch_id).as_slice())?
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
            let mut table = write.open_table(schema::ROOM_SCOPED_KEY_PARTS)?;
            table.remove(part_key(room_id, line_id, epoch_id).as_slice())?;
        }
        self.commit_durable(write)?;
        Ok(())
    }

    /// Holds `bundle` for `line_id` of `room_id`: its parts staged
    /// ([`Self::stage_room_scoped_key_bundle_parts`]), then listed
    /// ([`Self::list_room_scoped_key_bundle`]), the parts of the bundles the
    /// listing pushed out deleted. `false`, holding nothing, for a bundle past
    /// `budget`.
    pub fn put_room_scoped_key_bundle(
        &self,
        room_id: RoomId,
        line_id: RoomChannelId,
        bundle: &KeyBundle,
        held_at: u64,
        budget: HeldBundleBudget,
    ) -> Result<bool, RoomScopedKeyBundleError> {
        if !self.stage_room_scoped_key_bundle_parts(bundle, budget)? {
            return Ok(false);
        }
        let stale = self.list_room_scoped_key_bundle(&KeyBundleListing::of(
            room_id, line_id, bundle, held_at, budget,
        ))?;
        self.delete_room_scoped_key_bundle_parts(&stale)?;
        Ok(true)
    }

    /// Writes `bundle`'s header and chunks under its hash without listing it
    /// for any line: no custody counts it and nothing names it until
    /// [`Self::list_room_scoped_key_bundle`] does. The bulk of a bundle's
    /// write, which an off-lock rotation does before it takes the room lock.
    /// `false`, writing nothing, for a bundle past `budget`. Parts never
    /// listed -- a rotation that did not commit -- are deleted by
    /// [`Self::delete_room_scoped_key_bundle_parts`], or, after a crash, by
    /// [`Self::reclaim_unlisted_room_scoped_key_bundle_parts`] at the next
    /// open.
    pub fn stage_room_scoped_key_bundle_parts(
        &self,
        bundle: &KeyBundle,
        budget: HeldBundleBudget,
    ) -> Result<bool, RoomScopedKeyBundleError> {
        let bytes = bundle_bytes(bundle);
        if bytes > budget.max_bundle_bytes() || bytes > budget.max_space_bytes() {
            return Ok(false);
        }
        let hash = derive_key_bundle_hash(&bundle.header_bytes);
        // Durable here, off the room lock: the commit that lists the bundle
        // then flushes a few line rows, not the bundle's bytes.
        let write = self.begin_durable_write()?;
        {
            let mut table = write.open_table(schema::ROOM_SCOPED_KEY_BUNDLES)?;
            let parts = std::iter::once(&bundle.header_bytes).chain(&bundle.chunks);
            for (index, part) in parts.enumerate() {
                let index =
                    u16::try_from(index).map_err(|_| RoomScopedKeyBundleError::InvalidPart)?;
                table.insert(bundle_part_key(&hash, index).as_slice(), part.as_slice())?;
            }
        }
        self.commit_durable(write)?;
        Ok(true)
    }

    /// Lists the staged bundle `listing` names, in its own small write (the
    /// path a bundle received from a peer takes, [`Self::put_room_scoped_key_bundle`]);
    /// a rotation lists its own in its commit's write instead
    /// (`RoomScopedAdmissionBatch::key_bundle_listings`). Returns the bundles it
    /// pushed out, whose parts the caller deletes.
    pub fn list_room_scoped_key_bundle(
        &self,
        listing: &KeyBundleListing,
    ) -> Result<Vec<[u8; 32]>, RoomScopedKeyBundleError> {
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::None)?;
        let stale = list_in_write(&write, listing)?;
        write.commit()?;
        Ok(stale)
    }

    /// Deletes the parts of the bundles `hashes` names: ones a listing pushed
    /// out, or ones staged and never listed.
    pub fn delete_room_scoped_key_bundle_parts(
        &self,
        hashes: &[[u8; 32]],
    ) -> Result<(), RoomScopedKeyBundleError> {
        if hashes.is_empty() {
            return Ok(());
        }
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::None)?;
        {
            let mut table = write.open_table(schema::ROOM_SCOPED_KEY_BUNDLES)?;
            for hash in hashes {
                let first = bundle_part_key(hash, 0);
                let last = bundle_part_key(hash, u16::MAX);
                table.retain_in(first.as_slice()..=last.as_slice(), |_, _| false)?;
            }
        }
        write.commit()?;
        Ok(())
    }

    /// Deletes every bundle's parts no line lists: what a crash left between
    /// a rotation's staging and its listing, or between a listing and the
    /// deletion of what it pushed out. Run at open, before any rotation can
    /// be staging. Returns how many bundles' parts went.
    pub fn reclaim_unlisted_room_scoped_key_bundle_parts(
        &self,
    ) -> Result<usize, RoomScopedKeyBundleError> {
        let unlisted = {
            let read = self.database().begin_read()?;
            let table = read.open_table(schema::ROOM_SCOPED_KEY_BUNDLES)?;
            let mut listed = std::collections::BTreeSet::new();
            let first_line = [BUNDLE_LINE_KIND];
            let past_lines = [BUNDLE_LINE_KIND + 1];
            for row in table.range(first_line.as_slice()..past_lines.as_slice())? {
                let (key, _) = row?;
                let key = key.value();
                if key.len() == BUNDLE_LINE_KEY_BYTES {
                    let mut hash = [0_u8; 32];
                    hash.copy_from_slice(&key[BUNDLE_LINE_KEY_BYTES - 32..]);
                    listed.insert(hash);
                }
            }
            let mut unlisted = std::collections::BTreeSet::new();
            let first_part = [BUNDLE_PART_KIND];
            let past_parts = [BUNDLE_PART_KIND + 1];
            for row in table.range(first_part.as_slice()..past_parts.as_slice())? {
                let (key, _) = row?;
                let key = key.value();
                if key.len() == BUNDLE_PART_KEY_BYTES {
                    let mut hash = [0_u8; 32];
                    hash.copy_from_slice(&key[1..33]);
                    if !listed.contains(&hash) {
                        unlisted.insert(hash);
                    }
                }
            }
            unlisted
        };
        let unlisted: Vec<[u8; 32]> = unlisted.into_iter().collect();
        self.delete_room_scoped_key_bundle_parts(&unlisted)?;
        Ok(unlisted.len())
    }

    /// Drops every bundle held for `line_id` of `room_id`, parts and line row:
    /// an archived or deleted line keeps no custody.
    pub fn delete_room_scoped_key_bundles_of_line(
        &self,
        room_id: RoomId,
        line_id: RoomChannelId,
    ) -> Result<usize, RoomScopedKeyBundleError> {
        {
            let read = self.database().begin_read()?;
            let table = read.open_table(schema::ROOM_SCOPED_KEY_BUNDLES)?;
            if line_bundles(&table, room_id, line_id)?.is_empty() {
                return Ok(0);
            }
        }
        let write = self.begin_durable_write()?;
        let mut removed = 0;
        {
            let mut table = write.open_table(schema::ROOM_SCOPED_KEY_BUNDLES)?;
            for held in line_bundles(&table, room_id, line_id)? {
                remove_bundle(&mut table, room_id, line_id, &held.hash)?;
                removed += 1;
            }
        }
        self.commit_durable(write)?;
        Ok(removed)
    }

    /// Drops every bundle held for `room_id`: an archived Space keeps no
    /// custody on this device.
    pub fn delete_room_scoped_key_bundles(
        &self,
        room_id: RoomId,
    ) -> Result<usize, RoomScopedKeyBundleError> {
        let write = self.begin_durable_write()?;
        let mut removed = 0;
        {
            let mut table = write.open_table(schema::ROOM_SCOPED_KEY_BUNDLES)?;
            for (line, held) in room_bundles(&table, room_id)? {
                remove_bundle(&mut table, room_id, line, &held.hash)?;
                removed += 1;
            }
        }
        self.commit_durable(write)?;
        Ok(removed)
    }

    /// The bytes of every bundle this device holds for `room_id`.
    pub fn room_scoped_key_bundle_bytes(
        &self,
        room_id: RoomId,
    ) -> Result<u64, RoomScopedKeyBundleError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_KEY_BUNDLES)?;
        Ok(room_bundles(&table, room_id)?
            .iter()
            .map(|(_, held)| held.bytes)
            .sum())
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
            let mut parts = write.open_table(schema::ROOM_SCOPED_KEY_PARTS)?;
            let mut first = [0_u8; PART_KEY_BYTES];
            first[..32].copy_from_slice(room_id.as_bytes());
            let mut last = [0xff_u8; PART_KEY_BYTES];
            last[..32].copy_from_slice(room_id.as_bytes());
            parts.retain_in(first.as_slice()..=last.as_slice(), |_, _| {
                cleared += 1;
                false
            })?;
            let mut bundles = write.open_table(schema::ROOM_SCOPED_KEY_BUNDLES)?;
            let mut first = [0_u8; BUNDLE_LINE_KEY_BYTES];
            first[0] = BUNDLE_LINE_KIND;
            first[1..33].copy_from_slice(room_id.as_bytes());
            let mut last = [0xff_u8; BUNDLE_LINE_KEY_BYTES];
            last[0] = BUNDLE_LINE_KIND;
            last[1..33].copy_from_slice(room_id.as_bytes());
            let mut hashes = Vec::new();
            bundles.retain_in(first.as_slice()..=last.as_slice(), |key, _| {
                if let Ok(hash) = <[u8; 32]>::try_from(&key[65..]) {
                    hashes.push(hash);
                }
                false
            })?;
            for hash in &hashes {
                let first = bundle_part_key(hash, 0);
                let last = bundle_part_key(hash, u16::MAX);
                bundles.retain_in(first.as_slice()..=last.as_slice(), |_, _| false)?;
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
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_KEY_BUNDLES)?;
        Ok(table
            .get(bundle_part_key(hash, index).as_slice())?
            .map(|value| value.value().to_vec()))
    }

    /// The hashes of the bundles of `line_id` on `room_id` this device holds,
    /// newest first.
    pub fn room_scoped_key_bundles_of_line(
        &self,
        room_id: RoomId,
        line_id: RoomChannelId,
    ) -> Result<Vec<[u8; 32]>, RoomScopedKeyBundleError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_KEY_BUNDLES)?;
        let mut held = line_bundles(&table, room_id, line_id)?;
        held.sort_by_key(|held| {
            (
                std::cmp::Reverse(held.held_at),
                std::cmp::Reverse(held.received),
            )
        });
        Ok(held.into_iter().map(|held| held.hash).collect())
    }
}

/// One bundle row of a line: its hash, the line's own ordering, the sequence
/// this device received it in, and its bytes.
#[derive(Clone, Copy, Debug)]
struct HeldLineBundle {
    hash: [u8; 32],
    held_at: u64,
    received: u64,
    bytes: u64,
}

/// Each bundle of `line_id` on `room_id` held in `table`.
fn line_bundles(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    room_id: RoomId,
    line_id: RoomChannelId,
) -> Result<Vec<HeldLineBundle>, RoomScopedKeyBundleError> {
    let first = bundle_line_key(room_id, line_id, &[0; 32]);
    let last = bundle_line_key(room_id, line_id, &[0xff; 32]);
    let mut held = Vec::new();
    for row in table.range(first.as_slice()..=last.as_slice())? {
        let (key, value) = row?;
        let hash: [u8; 32] = key.value()[65..]
            .try_into()
            .map_err(|_| RoomScopedKeyBundleError::Corrupt)?;
        let (held_at, received, bytes) = decode_line_value(value.value())?;
        held.push(HeldLineBundle {
            hash,
            held_at,
            received,
            bytes,
        });
    }
    Ok(held)
}

/// Each bundle of every line of `room_id` held in `table`, with its line.
fn room_bundles(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    room_id: RoomId,
) -> Result<Vec<(RoomChannelId, HeldLineBundle)>, RoomScopedKeyBundleError> {
    let mut first = [0_u8; BUNDLE_LINE_KEY_BYTES];
    first[0] = BUNDLE_LINE_KIND;
    first[1..33].copy_from_slice(room_id.as_bytes());
    let mut last = [0xff_u8; BUNDLE_LINE_KEY_BYTES];
    last[0] = BUNDLE_LINE_KIND;
    last[1..33].copy_from_slice(room_id.as_bytes());
    let mut held = Vec::new();
    for row in table.range(first.as_slice()..=last.as_slice())? {
        let (key, value) = row?;
        let line: [u8; 32] = key.value()[33..65]
            .try_into()
            .map_err(|_| RoomScopedKeyBundleError::Corrupt)?;
        let hash: [u8; 32] = key.value()[65..]
            .try_into()
            .map_err(|_| RoomScopedKeyBundleError::Corrupt)?;
        let (held_at, received, bytes) = decode_line_value(value.value())?;
        held.push((
            RoomChannelId::from_bytes(line),
            HeldLineBundle {
                hash,
                held_at,
                received,
                bytes,
            },
        ));
    }
    Ok(held)
}

/// A staged bundle to list as held for one line of a room (see
/// [`Store::stage_room_scoped_key_bundle_parts`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyBundleListing {
    pub room_id: RoomId,
    pub line_id: RoomChannelId,
    pub hash: [u8; 32],
    pub held_at: u64,
    pub bytes: u64,
    pub budget: HeldBundleBudget,
}

impl KeyBundleListing {
    /// The listing of `bundle` for `line_id` of `room_id`, ordered in its
    /// line by `held_at`, kept within `budget`.
    #[must_use]
    pub fn of(
        room_id: RoomId,
        line_id: RoomChannelId,
        bundle: &KeyBundle,
        held_at: u64,
        budget: HeldBundleBudget,
    ) -> Self {
        Self {
            room_id,
            line_id,
            hash: derive_key_bundle_hash(&bundle.header_bytes),
            held_at,
            bytes: bundle_bytes(bundle),
            budget,
        }
    }
}

/// Lists `listing` in `write` and keeps the held set within its bounds: the
/// newest [`HELD_BUNDLES_PER_LINE`] of the line, and the room's within its
/// budget, oldest received first. The bundles pushed out lose their line row
/// here; their hashes are returned, their parts left for the caller to delete.
pub(crate) fn list_in_write(
    write: &redb::WriteTransaction,
    listing: &KeyBundleListing,
) -> Result<Vec<[u8; 32]>, RoomScopedKeyBundleError> {
    let KeyBundleListing {
        room_id,
        line_id,
        hash,
        held_at,
        bytes,
        budget,
    } = *listing;
    let mut stale = Vec::new();
    let mut table = write.open_table(schema::ROOM_SCOPED_KEY_BUNDLES)?;
    let received = room_bundles(&table, room_id)?
        .iter()
        .map(|(_, held)| held.received)
        .max()
        .unwrap_or(0)
        .saturating_add(1);
    table.insert(
        bundle_line_key(room_id, line_id, &hash).as_slice(),
        encode_line_value(held_at, received, bytes).as_slice(),
    )?;
    let mut held = line_bundles(&table, room_id, line_id)?;
    held.sort_by_key(|held| {
        (
            std::cmp::Reverse(held.held_at),
            std::cmp::Reverse(held.received),
        )
    });
    for old in held.into_iter().skip(HELD_BUNDLES_PER_LINE) {
        table.remove(bundle_line_key(room_id, line_id, &old.hash).as_slice())?;
        stale.push(old.hash);
    }
    let mut held = room_bundles(&table, room_id)?;
    let mut total = held.iter().map(|(_, held)| held.bytes).sum::<u64>();
    if total > budget.max_space_bytes() {
        held.sort_by_key(|(_, held)| (held.received, held.hash));
        for (line, old) in held {
            if total <= budget.max_space_bytes() {
                break;
            }
            // The just-listed bundle is the newest; the budget is at least one
            // maximal bundle, so it is never the one to go.
            if old.hash == hash {
                continue;
            }
            table.remove(bundle_line_key(room_id, line, &old.hash).as_slice())?;
            stale.push(old.hash);
            total = total.saturating_sub(old.bytes);
        }
    }
    Ok(stale)
}

/// Drops one held bundle's line row and every part row.
fn remove_bundle(
    table: &mut redb::Table<'_, &'static [u8], &'static [u8]>,
    room_id: RoomId,
    line_id: RoomChannelId,
    hash: &[u8; 32],
) -> Result<(), RoomScopedKeyBundleError> {
    table.remove(bundle_line_key(room_id, line_id, hash).as_slice())?;
    let first = bundle_part_key(hash, 0);
    let last = bundle_part_key(hash, u16::MAX);
    table.retain_in(first.as_slice()..=last.as_slice(), |_, _| false)?;
    Ok(())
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

store_error_from_redb!(RoomScopedKeyBundleError);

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

    /// Review (brick-start, claim 4): this device's own part of an epoch is on disk once it is
    /// kept. Custodians hold only a line's two newest bundles, so a part a crash lost could not
    /// always be fetched again. A write that fails makes the store open its database again from
    /// the file, which reads it as a crash leaves it.
    #[test]
    fn an_own_part_survives_a_crash_right_after_it_is_kept() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        let directory = tempfile::tempdir().unwrap();
        let full = Arc::new(AtomicBool::new(false));
        let store = Store::open_with_write_fault(directory.path(), Arc::clone(&full)).unwrap();
        let room = RoomId::from_bytes([1; 32]);
        let line = RoomChannelId::from_bytes([2; 32]);
        let epoch = ChannelKeyEpochId::from_bytes([3; 32]);
        let other = ChannelKeyEpochId::from_bytes([4; 32]);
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
        store
            .put_room_scoped_key_part(room, line, epoch, &part)
            .unwrap();
        full.store(true, Ordering::Release);
        assert!(
            store
                .delete_room_scoped_key_part(room, line, other)
                .is_err()
        );
        full.store(false, Ordering::Release);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while let Err(error) = store.delete_room_scoped_key_part(room, line, other) {
            assert!(
                std::time::Instant::now() < deadline,
                "the database never opened again: {error:?}"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(store.database_reopens() >= 1);
        assert_eq!(
            store.room_scoped_key_part(room, line, epoch).unwrap(),
            Some(part),
            "the kept part was not on disk"
        );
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
                .put_room_scoped_key_bundle(
                    room,
                    line,
                    bundle,
                    held_at as u64,
                    HeldBundleBudget {
                        line_devices: 10,
                        space_devices: 10,
                    },
                )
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

    /// External review (perf #1): an off-lock rotation stages a bundle's
    /// parts unlisted and lists them under the room lock. Staged parts no line
    /// lists -- a rotation that never committed, or a crash -- are found and
    /// deleted at open; a listing hands back the bundles it pushed out, whose
    /// parts stay until the caller deletes them.
    #[test]
    fn staged_parts_are_listed_or_reclaimed_and_a_listing_hands_back_what_it_pushed_out() {
        let (_directory, store) = store();
        let room = RoomId::from_bytes([1; 32]);
        let line = RoomChannelId::from_bytes([2; 32]);
        let budget = HeldBundleBudget {
            line_devices: 10,
            space_devices: 10,
        };
        let bundles: Vec<KeyBundle> = (20..24).map(bundle).collect();
        let hash = |bundle: &KeyBundle| derive_key_bundle_hash(&bundle.header_bytes);

        // A staged bundle no line lists holds nothing and is reclaimed.
        assert!(
            store
                .stage_room_scoped_key_bundle_parts(&bundles[0], budget)
                .unwrap()
        );
        assert!(
            store
                .room_scoped_key_bundles_of_line(room, line)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            store
                .reclaim_unlisted_room_scoped_key_bundle_parts()
                .unwrap(),
            1
        );
        assert_eq!(
            store
                .room_scoped_key_bundle_part(&hash(&bundles[0]), 0)
                .unwrap(),
            None
        );

        // Staged and listed: held, never reclaimed.
        for (held_at, bundle) in bundles[1..3].iter().enumerate() {
            assert!(
                store
                    .stage_room_scoped_key_bundle_parts(bundle, budget)
                    .unwrap()
            );
            let stale = store
                .list_room_scoped_key_bundle(&KeyBundleListing::of(
                    room,
                    line,
                    bundle,
                    held_at as u64,
                    budget,
                ))
                .unwrap();
            assert!(stale.is_empty());
        }
        assert_eq!(
            store
                .reclaim_unlisted_room_scoped_key_bundle_parts()
                .unwrap(),
            0
        );

        // A third listing pushes the oldest out: its line row goes, its parts
        // stay until deleted, and an open would reclaim them too.
        assert!(
            store
                .stage_room_scoped_key_bundle_parts(&bundles[3], budget)
                .unwrap()
        );
        let stale = store
            .list_room_scoped_key_bundle(&KeyBundleListing::of(room, line, &bundles[3], 9, budget))
            .unwrap();
        assert_eq!(stale, vec![hash(&bundles[1])]);
        assert_eq!(
            store.room_scoped_key_bundles_of_line(room, line).unwrap(),
            vec![hash(&bundles[3]), hash(&bundles[2])]
        );
        assert!(
            store
                .room_scoped_key_bundle_part(&hash(&bundles[1]), 0)
                .unwrap()
                .is_some()
        );
        store.delete_room_scoped_key_bundle_parts(&stale).unwrap();
        assert_eq!(
            store
                .room_scoped_key_bundle_part(&hash(&bundles[1]), 0)
                .unwrap(),
            None
        );
        assert_eq!(
            store
                .reclaim_unlisted_room_scoped_key_bundle_parts()
                .unwrap(),
            0
        );
        assert!(
            store
                .room_scoped_key_bundle_part(&hash(&bundles[3]), 0)
                .unwrap()
                .is_some()
        );
    }

    /// External review (perf #1): a rotation lists its staged bundle only in
    /// the write that commits its announcement. A commit that fails -- here a
    /// write fault, as a full disk or a crash leaves it -- lists nothing and
    /// pushes nothing out; after a reopen the staged parts are no line's and
    /// are reclaimed, and the line still holds its two bundles with their
    /// parts.
    #[test]
    fn a_failed_commit_lists_nothing_and_a_reopen_reclaims_the_staged_parts() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        let directory = tempfile::tempdir().unwrap();
        let room = RoomId::from_bytes([1; 32]);
        let line = RoomChannelId::from_bytes([2; 32]);
        let budget = HeldBundleBudget {
            line_devices: 10,
            space_devices: 10,
        };
        let bundles: Vec<KeyBundle> = (30..33).map(bundle).collect();
        let hash = |bundle: &KeyBundle| derive_key_bundle_hash(&bundle.header_bytes);
        let commit = |store: &Store, bundle: &KeyBundle, held_at: u64| {
            store.commit_room_scoped_admission(
                &crate::RoomScopedAdmissionBatch {
                    room_id: room,
                    operations: hub_core::bounded::BoundedVec::new(Vec::new()).unwrap(),
                    objects: hub_core::bounded::BoundedVec::new(Vec::new()).unwrap(),
                    index: crate::RoomScopedIndexDelta::for_room(room),
                    deletion_work: false,
                    key_bundle_listings: vec![KeyBundleListing::of(
                        room, line, bundle, held_at, budget,
                    )],
                },
                u64::MAX,
            )
        };
        {
            let full = Arc::new(AtomicBool::new(false));
            let store = Store::open_with_write_fault(directory.path(), Arc::clone(&full)).unwrap();
            for (held_at, bundle) in bundles[..2].iter().enumerate() {
                assert!(
                    store
                        .stage_room_scoped_key_bundle_parts(bundle, budget)
                        .unwrap()
                );
                let outcome = commit(&store, bundle, held_at as u64).unwrap();
                assert!(outcome.stale_key_bundles.is_empty());
            }
            assert!(
                store
                    .stage_room_scoped_key_bundle_parts(&bundles[2], budget)
                    .unwrap()
            );
            full.store(true, Ordering::SeqCst);
            assert!(commit(&store, &bundles[2], 9).is_err());
            full.store(false, Ordering::SeqCst);
            assert_eq!(
                store.room_scoped_key_bundles_of_line(room, line).unwrap(),
                vec![hash(&bundles[1]), hash(&bundles[0])],
                "the failed commit listed nothing and pushed nothing out"
            );
        }
        // The process ends before anything else. The staged parts were
        // written durably and no line lists them: the open's reclaim takes them.
        let store = Store::open(Some(directory.path())).unwrap();
        assert_eq!(
            store
                .reclaim_unlisted_room_scoped_key_bundle_parts()
                .unwrap(),
            1
        );
        assert_eq!(
            store
                .room_scoped_key_bundle_part(&hash(&bundles[2]), 0)
                .unwrap(),
            None
        );
        assert_eq!(
            store.room_scoped_key_bundles_of_line(room, line).unwrap(),
            vec![hash(&bundles[1]), hash(&bundles[0])]
        );
        for bundle in &bundles[..2] {
            assert!(
                store
                    .room_scoped_key_bundle_part(&hash(bundle), 0)
                    .unwrap()
                    .is_some()
            );
        }
    }

    /// A bundle larger than the line's member devices justify is refused, and
    /// a Space's held bytes never exceed its own member budget: the oldest
    /// receipt leaves first.
    #[test]
    fn custody_refuses_an_unjustified_bundle_and_evicts_the_oldest_receipt() {
        let (_directory, store) = store();
        let room = RoomId::from_bytes([1; 32]);
        let line = RoomChannelId::from_bytes([2; 32]);
        let first = bundle(10);
        let second = bundle(11);
        let first_hash = derive_key_bundle_hash(&first.header_bytes);
        let second_hash = derive_key_bundle_hash(&second.header_bytes);
        let size = bundle_bytes(&first);
        assert_eq!(size, bundle_bytes(&second), "the fixture bundles match");
        // Enough for one bundle of this size, not two.
        let space_devices = usize::try_from(size / 280 + 1).unwrap();
        let budget = HeldBundleBudget {
            line_devices: 10,
            space_devices,
        };
        assert!(budget.max_bundle_bytes() > size);
        assert!(budget.max_space_bytes() >= size);
        assert!(budget.max_space_bytes() < 2 * size);

        assert!(
            store
                .put_room_scoped_key_bundle(room, line, &first, 1, budget)
                .unwrap()
        );
        assert!(
            store
                .put_room_scoped_key_bundle(room, line, &second, 2, budget)
                .unwrap()
        );
        assert_eq!(
            store.room_scoped_key_bundles_of_line(room, line).unwrap(),
            vec![second_hash],
            "the oldest receipt leaves when the Space budget is crossed"
        );
        assert_eq!(
            store.room_scoped_key_bundle_part(&first_hash, 0).unwrap(),
            None,
            "the evicted bundle's parts are gone"
        );
        assert!(
            store.room_scoped_key_bundle_bytes(room).unwrap() <= budget.max_space_bytes(),
            "never over the Space's member budget"
        );

        let unjustified = bundle(12);
        let refused = HeldBundleBudget {
            line_devices: 1,
            space_devices: 100,
        };
        assert!(
            !store
                .put_room_scoped_key_bundle(room, line, &unjustified, 3, refused)
                .unwrap(),
            "a bundle over its line's member devices is refused"
        );
        assert_eq!(
            store.room_scoped_key_bundles_of_line(room, line).unwrap(),
            vec![second_hash],
            "the refused bundle changed nothing"
        );
    }

    /// Deleting one line keeps another line's custody of the same Space.
    #[test]
    fn deleting_a_line_drops_only_that_lines_bundles() {
        let (_directory, store) = store();
        let room = RoomId::from_bytes([1; 32]);
        let first_line = RoomChannelId::from_bytes([2; 32]);
        let second_line = RoomChannelId::from_bytes([3; 32]);
        let first = bundle(10);
        let second = bundle(11);
        let first_hash = derive_key_bundle_hash(&first.header_bytes);
        let second_hash = derive_key_bundle_hash(&second.header_bytes);
        let budget = HeldBundleBudget {
            line_devices: 10,
            space_devices: 10,
        };
        assert!(
            store
                .put_room_scoped_key_bundle(room, first_line, &first, 1, budget)
                .unwrap()
        );
        assert!(
            store
                .put_room_scoped_key_bundle(room, second_line, &second, 2, budget)
                .unwrap()
        );
        assert_eq!(
            store
                .delete_room_scoped_key_bundles_of_line(room, first_line)
                .unwrap(),
            1
        );
        assert_eq!(
            store
                .room_scoped_key_bundles_of_line(room, first_line)
                .unwrap(),
            Vec::<[u8; 32]>::new()
        );
        assert_eq!(
            store.room_scoped_key_bundle_part(&first_hash, 0).unwrap(),
            None
        );
        assert_eq!(
            store
                .room_scoped_key_bundles_of_line(room, second_line)
                .unwrap(),
            vec![second_hash]
        );
    }
}
