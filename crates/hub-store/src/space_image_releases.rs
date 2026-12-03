//! 2026-12-02 covers: this device's own uploads of replaced Space images that
//! wait for the record that replaced them to settle. Latest-state: one row per
//! Space image slot -- the avatar, the banner or one channel's cover -- holding
//! the replaced image and when it may go; a newer replacement in the same slot
//! overwrites it and the release removes it. Durable, so a restart inside the
//! wait still finishes the release. Local bookkeeping only: nothing here is
//! signed or synced.

use hub_core::ids::{CiphertextBlobHash, ContentId, RoomChannelId, RoomId};
use redb::{ReadableDatabase, ReadableTable};

use crate::{Store, StoreError, schema};

const AVATAR: u8 = 0;
const BANNER: u8 = 1;
const CHANNEL: u8 = 2;
const VALUE_BYTES: usize = 32 + 32 + 8 + 8;

/// One Space image slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SpaceImageSlot {
    Avatar,
    Banner,
    Channel(RoomChannelId),
}

/// A replaced image this device uploaded, and when its upload may go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpaceImageRelease {
    pub content_id: ContentId,
    pub ciphertext_blob_hash: CiphertextBlobHash,
    pub ciphertext_bytes: u64,
    pub due_at_ms: u64,
}

fn key(room_id: RoomId, slot: SpaceImageSlot) -> Vec<u8> {
    let mut key = Vec::with_capacity(32 + 1 + 32);
    key.extend_from_slice(room_id.as_bytes());
    match slot {
        SpaceImageSlot::Avatar => key.push(AVATAR),
        SpaceImageSlot::Banner => key.push(BANNER),
        SpaceImageSlot::Channel(channel_id) => {
            key.push(CHANNEL);
            key.extend_from_slice(channel_id.as_bytes());
        }
    }
    key
}

fn decode_key(key: &[u8]) -> Option<(RoomId, SpaceImageSlot)> {
    let room_id = RoomId::from_bytes(key.get(..32)?.try_into().ok()?);
    let slot = match (key.get(32)?, key.len()) {
        (&AVATAR, 33) => SpaceImageSlot::Avatar,
        (&BANNER, 33) => SpaceImageSlot::Banner,
        (&CHANNEL, 65) => {
            SpaceImageSlot::Channel(RoomChannelId::from_bytes(key.get(33..)?.try_into().ok()?))
        }
        _ => return None,
    };
    Some((room_id, slot))
}

fn encode_value(release: &SpaceImageRelease) -> [u8; VALUE_BYTES] {
    let mut value = [0; VALUE_BYTES];
    value[..32].copy_from_slice(release.content_id.as_bytes());
    value[32..64].copy_from_slice(release.ciphertext_blob_hash.as_bytes());
    value[64..72].copy_from_slice(&release.ciphertext_bytes.to_be_bytes());
    value[72..].copy_from_slice(&release.due_at_ms.to_be_bytes());
    value
}

fn decode_value(value: &[u8]) -> Option<SpaceImageRelease> {
    let value: &[u8; VALUE_BYTES] = value.try_into().ok()?;
    Some(SpaceImageRelease {
        content_id: ContentId::from_bytes(value[..32].try_into().ok()?),
        ciphertext_blob_hash: CiphertextBlobHash::from_bytes(value[32..64].try_into().ok()?),
        ciphertext_bytes: u64::from_be_bytes(value[64..72].try_into().ok()?),
        due_at_ms: u64::from_be_bytes(value[72..].try_into().ok()?),
    })
}

impl Store {
    /// Keeps `release` as `slot`'s waiting upload, in place of the one it
    /// held, which is returned: that one is no longer waited for.
    pub fn put_space_image_release(
        &self,
        room_id: RoomId,
        slot: SpaceImageSlot,
        release: &SpaceImageRelease,
    ) -> Result<Option<SpaceImageRelease>, StoreError> {
        let write = crate::durable_write(&self.database())?;
        let mut table = write.open_table(schema::SPACE_IMAGE_RELEASES)?;
        let replaced = table
            .insert(
                key(room_id, slot).as_slice(),
                encode_value(release).as_slice(),
            )?
            .and_then(|value| decode_value(value.value()));
        drop(table);
        write.commit()?;
        Ok(replaced.filter(|previous| previous.content_id != release.content_id))
    }

    /// Every waiting upload, in key order. One row per Space image slot that
    /// was replaced inside the wait, so the table stays small.
    pub fn space_image_releases(
        &self,
    ) -> Result<Vec<(RoomId, SpaceImageSlot, SpaceImageRelease)>, StoreError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::SPACE_IMAGE_RELEASES)?;
        let mut releases = Vec::new();
        for row in table.iter()? {
            let (key, value) = row?;
            if let (Some((room_id, slot)), Some(release)) =
                (decode_key(key.value()), decode_value(value.value()))
            {
                releases.push((room_id, slot, release));
            }
        }
        Ok(releases)
    }

    /// Removes `slot`'s row if it still holds the upload of `content_id`; a
    /// newer replacement written since stays.
    pub fn remove_space_image_release(
        &self,
        room_id: RoomId,
        slot: SpaceImageSlot,
        content_id: ContentId,
    ) -> Result<(), StoreError> {
        let write = crate::durable_write(&self.database())?;
        {
            let mut table = write.open_table(schema::SPACE_IMAGE_RELEASES)?;
            let key = key(room_id, slot);
            let held = table
                .get(key.as_slice())?
                .and_then(|value| decode_value(value.value()));
            if held.is_some_and(|held| held.content_id == content_id) {
                table.remove(key.as_slice())?;
            }
        }
        write.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(marker: u8, due_at_ms: u64) -> SpaceImageRelease {
        SpaceImageRelease {
            content_id: ContentId::from_bytes([marker; 32]),
            ciphertext_blob_hash: CiphertextBlobHash::from_bytes([marker.wrapping_add(1); 32]),
            ciphertext_bytes: u64::from(marker) * 1_000,
            due_at_ms,
        }
    }

    #[test]
    fn space_image_releases_keep_one_row_per_slot_across_a_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let room_id = RoomId::from_bytes([7; 32]);
        let channel = SpaceImageSlot::Channel(RoomChannelId::from_bytes([9; 32]));
        {
            let store = Store::open(Some(dir.path())).unwrap();
            assert_eq!(
                store
                    .put_space_image_release(room_id, SpaceImageSlot::Banner, &release(1, 10))
                    .unwrap(),
                None
            );
            // A newer replacement in the slot overwrites the row and hands
            // back the one it held.
            assert_eq!(
                store
                    .put_space_image_release(room_id, SpaceImageSlot::Banner, &release(2, 20))
                    .unwrap(),
                Some(release(1, 10))
            );
            store
                .put_space_image_release(room_id, channel, &release(3, 30))
                .unwrap();
            store
                .put_space_image_release(room_id, SpaceImageSlot::Avatar, &release(4, 40))
                .unwrap();
            // A stale removal leaves the newer row.
            store
                .remove_space_image_release(
                    room_id,
                    SpaceImageSlot::Banner,
                    ContentId::from_bytes([1; 32]),
                )
                .unwrap();
        }
        let store = Store::open(Some(dir.path())).unwrap();
        assert_eq!(
            store.space_image_releases().unwrap(),
            vec![
                (room_id, SpaceImageSlot::Avatar, release(4, 40)),
                (room_id, SpaceImageSlot::Banner, release(2, 20)),
                (room_id, channel, release(3, 30)),
            ]
        );
        store
            .remove_space_image_release(room_id, channel, ContentId::from_bytes([3; 32]))
            .unwrap();
        assert_eq!(store.space_image_releases().unwrap().len(), 2);
    }
}
