//! Redacted member profiles for the scoped protocol (plan slice S47b, ADR
//! 0039): per (room, account), the newest room member profile card this
//! device verified, as its signer device signed it.
//!
//! `hub-app`'s member profile exchange is the only writer: it puts a card
//! only after checking its signature against the exact manifest it names and
//! its author's current membership, deletes a member's row on its removal
//! and a Space's rows as this device leaves it, and reads a Space's rows to
//! name its members and to serve them to peers missing some. This table
//! checks only a card's shape, never its signature or membership, and
//! enforces on its own that a row's card names the row's room and account
//! and that a row yields only to a card of a higher profile revision, or
//! (plan slice FF1) of the same revision with another friend code, issued
//! later ([`RoomScopedMemberProfilePut`]): a member's shown name never goes
//! back, and a new or rotated friend code reaches the Space without a
//! rename.
//!
//! A put is committed without waiting for the disk (redb's
//! `Durability::None`), riding the next immediately durable commit to this
//! store: a crash that loses one only shows the older name until the member
//! is heard from again. A delete waits for the disk.

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{AccountId, RoomId},
    room_member_profile_card::RoomMemberProfileCard,
};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use crate::{Store, StoreError, schema};

const KEY_BYTES: usize = RoomId::BYTE_LEN + AccountId::BYTE_LEN;
const VALUE_VERSION: u16 = 1;
/// The version; the canonical signed card fills the rest of the value.
const VALUE_FIXED_BYTES: usize = size_of::<u16>();

/// Per-store cap on member profile rows: one per member account of each
/// Space this device is in, far below this at MVP scale (500 members per
/// Space), kept as a hard ceiling so a runaway caller cannot grow the table
/// without bound.
pub const MAX_ROOM_SCOPED_MEMBER_PROFILES: usize = 65_536;

/// What a put did with its card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoomScopedMemberProfilePut {
    /// The card is its member's newest: it was stored.
    Stored,
    /// The row held a card this one does not supersede: nothing changed.
    Unchanged,
}

impl Store {
    /// Puts `card` as its (room, account) row, committed without waiting for
    /// the disk (see the module doc), unless the row holds a card it does not
    /// supersede. Refuses a malformed card, and a new row once the table
    /// holds [`MAX_ROOM_SCOPED_MEMBER_PROFILES`].
    pub fn put_room_scoped_member_profile(
        &self,
        card: &RoomMemberProfileCard,
    ) -> Result<RoomScopedMemberProfilePut, RoomScopedMemberProfileError> {
        let unsigned = &card.unsigned;
        let key = encode_key(unsigned.room_id, unsigned.account_id);
        let value = encode_value(card)?;
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::None)
            .map_err(StoreError::from)?;
        let put = {
            let mut table = write
                .open_table(schema::ROOM_SCOPED_MEMBER_PROFILES)
                .map_err(StoreError::from)?;
            let held = table
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .map(|row| decode_row(key.as_slice(), row.value()))
                .transpose()?;
            match held {
                Some(held) if !supersedes(unsigned, &held.unsigned) => {
                    RoomScopedMemberProfilePut::Unchanged
                }
                held => {
                    if held.is_none() {
                        ensure_capacity(table.len().map_err(StoreError::from)?)?;
                    }
                    table
                        .insert(key.as_slice(), value.as_slice())
                        .map_err(StoreError::from)?;
                    RoomScopedMemberProfilePut::Stored
                }
            }
        };
        match put {
            RoomScopedMemberProfilePut::Stored => write.commit().map_err(StoreError::from)?,
            RoomScopedMemberProfilePut::Unchanged => write.abort().map_err(StoreError::from)?,
        }
        Ok(put)
    }

    /// Every member's card in `room_id`, in ascending account order: one
    /// prefix scan.
    pub fn room_scoped_member_profiles(
        &self,
        room_id: RoomId,
    ) -> Result<Vec<RoomMemberProfileCard>, RoomScopedMemberProfileError> {
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let table = read
            .open_table(schema::ROOM_SCOPED_MEMBER_PROFILES)
            .map_err(StoreError::from)?;
        let start = encode_key(room_id, AccountId::from_bytes([0; 32]));
        let end = encode_key(room_id, AccountId::from_bytes([u8::MAX; 32]));
        let mut cards = Vec::new();
        for row in table
            .range(start.as_slice()..=end.as_slice())
            .map_err(StoreError::from)?
        {
            let (key, value) = row.map_err(StoreError::from)?;
            cards.push(decode_row(key.value(), value.value())?);
        }
        Ok(cards)
    }

    /// `account_id`'s card in `room_id`, if one is stored: one point read
    /// (test round 1, T9), for a reader that wants one card with its photo
    /// without decoding every card of the Space.
    pub fn room_scoped_member_profile(
        &self,
        room_id: RoomId,
        account_id: AccountId,
    ) -> Result<Option<RoomMemberProfileCard>, RoomScopedMemberProfileError> {
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let table = read
            .open_table(schema::ROOM_SCOPED_MEMBER_PROFILES)
            .map_err(StoreError::from)?;
        let key = encode_key(room_id, account_id);
        table
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .map(|row| decode_row(key.as_slice(), row.value()))
            .transpose()
    }

    /// Deletes the cards of `accounts` in `room_id`, waiting for the disk, as
    /// their removal asks; returns how many rows went.
    pub fn delete_room_scoped_member_profiles(
        &self,
        room_id: RoomId,
        accounts: &[AccountId],
    ) -> Result<usize, RoomScopedMemberProfileError> {
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        let deleted = {
            let mut table = write
                .open_table(schema::ROOM_SCOPED_MEMBER_PROFILES)
                .map_err(StoreError::from)?;
            let mut deleted = 0;
            for account_id in accounts {
                let key = encode_key(room_id, *account_id);
                if table
                    .remove(key.as_slice())
                    .map_err(StoreError::from)?
                    .is_some()
                {
                    deleted += 1;
                }
            }
            deleted
        };
        if deleted == 0 {
            write.abort().map_err(StoreError::from)?;
        } else {
            write.commit().map_err(StoreError::from)?;
        }
        Ok(deleted)
    }

    /// Deletes every member's card in `room_id`, waiting for the disk, as this
    /// device leaving the Space asks; returns how many rows went.
    pub fn clear_room_scoped_member_profiles(
        &self,
        room_id: RoomId,
    ) -> Result<usize, RoomScopedMemberProfileError> {
        let accounts: Vec<AccountId> = self
            .room_scoped_member_profiles(room_id)?
            .into_iter()
            .map(|card| card.unsigned.account_id)
            .collect();
        self.delete_room_scoped_member_profiles(room_id, &accounts)
    }
}

fn ensure_capacity(count: u64) -> Result<(), RoomScopedMemberProfileError> {
    let maximum = u64::try_from(MAX_ROOM_SCOPED_MEMBER_PROFILES)
        .expect("room-scoped member profile bound fits u64");
    if count > maximum {
        return Err(RoomScopedMemberProfileError::Corrupt);
    }
    if count == maximum {
        return Err(RoomScopedMemberProfileError::QuotaExceeded);
    }
    Ok(())
}

/// Whether `card` replaces `held` (see the module doc): a higher profile
/// revision, or the same revision with another friend code, issued later.
fn supersedes(
    card: &hub_core::room_member_profile_card::RoomMemberProfileCardUnsigned,
    held: &hub_core::room_member_profile_card::RoomMemberProfileCardUnsigned,
) -> bool {
    card.profile_revision > held.profile_revision
        || (card.profile_revision == held.profile_revision
            && card.friend_code != held.friend_code
            && card.issued_at_ms > held.issued_at_ms)
}

fn encode_key(room_id: RoomId, account_id: AccountId) -> [u8; KEY_BYTES] {
    let mut key = [0_u8; KEY_BYTES];
    key[..RoomId::BYTE_LEN].copy_from_slice(room_id.as_bytes());
    key[RoomId::BYTE_LEN..].copy_from_slice(account_id.as_bytes());
    key
}

fn encode_value(card: &RoomMemberProfileCard) -> Result<Vec<u8>, RoomScopedMemberProfileError> {
    let card =
        encode_canonical_body(card).map_err(|_| RoomScopedMemberProfileError::InvalidCard)?;
    let mut value = Vec::with_capacity(VALUE_FIXED_BYTES + card.len());
    value.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    value.extend_from_slice(&card);
    Ok(value)
}

/// Decodes one row, checking the card's shape and that it names the row's
/// own room and account.
fn decode_row(
    key: &[u8],
    value: &[u8],
) -> Result<RoomMemberProfileCard, RoomScopedMemberProfileError> {
    if key.len() != KEY_BYTES || value.len() <= VALUE_FIXED_BYTES {
        return Err(RoomScopedMemberProfileError::Corrupt);
    }
    let mut version = [0_u8; 2];
    version.copy_from_slice(&value[..VALUE_FIXED_BYTES]);
    if u16::from_be_bytes(version) != VALUE_VERSION {
        return Err(RoomScopedMemberProfileError::Corrupt);
    }
    let card = decode_canonical_body::<RoomMemberProfileCard>(&value[VALUE_FIXED_BYTES..])
        .map_err(|_| RoomScopedMemberProfileError::Corrupt)?;
    if encode_key(card.unsigned.room_id, card.unsigned.account_id).as_slice() != key {
        return Err(RoomScopedMemberProfileError::Corrupt);
    }
    Ok(card)
}

/// Drops the rows that no longer decode, so the store still opens after an update changed the
/// card's shape (test round 1: T9 gave it a photo, and a store from before held cards without
/// one). The table is a cache of other people's signed cards, which they publish again; nothing
/// else is touched. Returns how many rows went.
pub(crate) fn drop_undecodable(database: &redb::Database) -> Result<usize, StoreError> {
    let stale: Vec<Vec<u8>> = {
        let read = database.begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_MEMBER_PROFILES)?;
        let mut stale = Vec::new();
        for row in table.iter()? {
            let (key, value) = row?;
            if decode_row(key.value(), value.value()).is_err() {
                stale.push(key.value().to_vec());
            }
        }
        stale
    };
    if stale.is_empty() {
        return Ok(0);
    }
    let write = database.begin_write()?;
    {
        let mut table = write.open_table(schema::ROOM_SCOPED_MEMBER_PROFILES)?;
        for key in &stale {
            table.remove(key.as_slice())?;
        }
    }
    write.commit()?;
    Ok(stale.len())
}

pub(crate) fn audit(database: &redb::Database) -> Result<(), StoreError> {
    let read = database.begin_read()?;
    let table = read.open_table(schema::ROOM_SCOPED_MEMBER_PROFILES)?;
    if table.len()? > MAX_ROOM_SCOPED_MEMBER_PROFILES as u64 {
        return Err(StoreError::Corrupt(
            "room-scoped member profile table exceeds its bound",
        ));
    }
    for row in table.iter()? {
        let (key, value) = row?;
        decode_row(key.value(), value.value())
            .map_err(|_| StoreError::Corrupt("room-scoped member profile row is invalid"))?;
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum RoomScopedMemberProfileError {
    #[error("room-scoped member profile card is malformed")]
    InvalidCard,
    #[error("room-scoped member profile table is full")]
    QuotaExceeded,
    #[error("room-scoped member profile table is corrupt")]
    Corrupt,
    #[error(transparent)]
    Store(#[from] StoreError),
}

#[cfg(test)]
mod tests {
    use hub_core::{
        domain::ProfileDisplayName,
        ids::{DeviceId, ManifestId},
        room_member_profile_card::{MemberFriendCode, RoomMemberProfileCardUnsigned},
        wire::{Ed25519PublicKey, Ed25519Signature, WireVersion},
    };

    use super::*;

    fn card(room: u8, account: u8, revision: u64, name: &str) -> RoomMemberProfileCard {
        RoomMemberProfileCard {
            version: WireVersion::new(),
            unsigned: RoomMemberProfileCardUnsigned {
                version: WireVersion::new(),
                room_id: RoomId::from_bytes([room; 32]),
                account_id: AccountId::from_bytes([account; 32]),
                manifest_id: ManifestId::from_bytes([4; 32]),
                manifest_generation: 1,
                signer_device_id: DeviceId::from_bytes([5; 32]),
                signer_device_generation: 1,
                signer_public_key: Ed25519PublicKey::from_bytes([6; 32]),
                profile_revision: revision,
                display_name: ProfileDisplayName::new(name.to_owned()).unwrap(),
                issued_at_ms: 1_790_000_000_000,
                friend_code: None,
                small_avatar: None,
            },
            device_signature: Ed25519Signature::from_bytes([9; 64]),
        }
    }

    fn names(store: &Store, room: u8) -> Vec<(AccountId, String)> {
        store
            .room_scoped_member_profiles(RoomId::from_bytes([room; 32]))
            .unwrap()
            .into_iter()
            .map(|card| {
                (
                    card.unsigned.account_id,
                    card.unsigned.display_name.as_str().to_owned(),
                )
            })
            .collect()
    }

    /// A card an older version stored in a shape this one does not read (T9 added the photo) is
    /// dropped when the store opens, instead of failing the open; readable cards stay.
    #[test]
    fn a_card_in_an_older_shape_is_dropped_when_the_store_opens() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        store
            .put_room_scoped_member_profile(&card(1, 3, 2, "Ada"))
            .unwrap();
        let path = store.database_path();
        drop(store);
        let database = redb::Database::open(&path).unwrap();
        let write = database.begin_write().unwrap();
        {
            let mut table = write
                .open_table(schema::ROOM_SCOPED_MEMBER_PROFILES)
                .unwrap();
            let key = encode_key(RoomId::from_bytes([1; 32]), AccountId::from_bytes([7; 32]));
            let mut old = VALUE_VERSION.to_be_bytes().to_vec();
            old.extend_from_slice(&[1, 2, 3]);
            table.insert(key.as_slice(), old.as_slice()).unwrap();
        }
        write.commit().unwrap();
        drop(database);

        let store = Store::open(Some(temp.path())).unwrap();
        assert_eq!(
            names(&store, 1),
            vec![(AccountId::from_bytes([3; 32]), "Ada".to_owned())]
        );
    }

    #[test]
    fn a_member_s_name_only_moves_to_a_higher_revision() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let account = AccountId::from_bytes([3; 32]);

        assert_eq!(
            store
                .put_room_scoped_member_profile(&card(1, 3, 2, "Ada"))
                .unwrap(),
            RoomScopedMemberProfilePut::Stored
        );
        for stale in [card(1, 3, 1, "Old"), card(1, 3, 2, "Same revision")] {
            assert_eq!(
                store.put_room_scoped_member_profile(&stale).unwrap(),
                RoomScopedMemberProfilePut::Unchanged
            );
        }
        assert_eq!(names(&store, 1), vec![(account, "Ada".to_owned())]);
        assert_eq!(
            store
                .put_room_scoped_member_profile(&card(1, 3, 3, "Ada Lovelace"))
                .unwrap(),
            RoomScopedMemberProfilePut::Stored
        );
        assert_eq!(names(&store, 1), vec![(account, "Ada Lovelace".to_owned())]);
        // Test round 1, T9: one card reads by its Space and account.
        let room = RoomId::from_bytes([1; 32]);
        assert_eq!(
            store.room_scoped_member_profile(room, account).unwrap(),
            Some(card(1, 3, 3, "Ada Lovelace"))
        );
        assert_eq!(
            store
                .room_scoped_member_profile(room, AccountId::from_bytes([4; 32]))
                .unwrap(),
            None
        );

        // Rows are per Space, and survive a reopen through the audit.
        store
            .put_room_scoped_member_profile(&card(2, 3, 1, "Elsewhere"))
            .unwrap();
        drop(store);
        let store = Store::open(Some(temp.path())).unwrap();
        assert_eq!(names(&store, 1), vec![(account, "Ada Lovelace".to_owned())]);
        assert_eq!(names(&store, 2), vec![(account, "Elsewhere".to_owned())]);
    }

    #[test]
    fn removal_and_leaving_delete_rows() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        for account in [3, 4, 5] {
            store
                .put_room_scoped_member_profile(&card(1, account, 1, "Member"))
                .unwrap();
        }
        store
            .put_room_scoped_member_profile(&card(2, 3, 1, "Other Space"))
            .unwrap();

        let removed = [
            AccountId::from_bytes([4; 32]),
            AccountId::from_bytes([9; 32]),
        ];
        assert_eq!(
            store
                .delete_room_scoped_member_profiles(RoomId::from_bytes([1; 32]), &removed)
                .unwrap(),
            1
        );
        assert_eq!(names(&store, 1).len(), 2);
        assert_eq!(
            store
                .clear_room_scoped_member_profiles(RoomId::from_bytes([1; 32]))
                .unwrap(),
            2
        );
        assert!(names(&store, 1).is_empty());
        assert_eq!(names(&store, 2).len(), 1);
    }

    #[test]
    fn a_malformed_card_is_refused_and_a_foreign_row_is_corrupt() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let mut unsigned = card(1, 3, 1, "Ada");
        unsigned.device_signature = Ed25519Signature::from_bytes([0; 64]);
        assert!(matches!(
            store.put_room_scoped_member_profile(&unsigned),
            Err(RoomScopedMemberProfileError::InvalidCard)
        ));

        // A row whose card names another account than its key.
        let value = encode_value(&card(1, 4, 1, "Mallory")).unwrap();
        let key = encode_key(RoomId::from_bytes([1; 32]), AccountId::from_bytes([3; 32]));
        assert!(matches!(
            decode_row(&key, &value),
            Err(RoomScopedMemberProfileError::Corrupt)
        ));
    }

    /// Plan slice FF1: a card of the same revision replaces the row only
    /// with another friend code, issued later; the same code again changes
    /// nothing, so re-greetings never ripple through a Space.
    #[test]
    fn a_new_friend_code_of_the_same_revision_supersedes_only_when_later() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let with_code = |code: &[u8; 10], issued_at_ms: u64| {
            let mut card = card(1, 3, 2, "Ada");
            card.unsigned.friend_code = MemberFriendCode::new(*code);
            card.unsigned.issued_at_ms = issued_at_ms;
            card
        };
        store
            .put_room_scoped_member_profile(&card(1, 3, 2, "Ada"))
            .unwrap();
        let first = with_code(b"7K2P9QXMAB", 1_790_000_001_000);
        assert_eq!(
            store.put_room_scoped_member_profile(&first).unwrap(),
            RoomScopedMemberProfilePut::Stored
        );
        for unchanged in [
            with_code(b"7K2P9QXMAB", 1_790_000_002_000),
            with_code(b"4XH2K9MQ7R", 1_790_000_000_500),
        ] {
            assert_eq!(
                store.put_room_scoped_member_profile(&unchanged).unwrap(),
                RoomScopedMemberProfilePut::Unchanged
            );
        }
        let rotated = with_code(b"4XH2K9MQ7R", 1_790_000_003_000);
        assert_eq!(
            store.put_room_scoped_member_profile(&rotated).unwrap(),
            RoomScopedMemberProfilePut::Stored
        );
        let held = store
            .room_scoped_member_profiles(RoomId::from_bytes([1; 32]))
            .unwrap();
        assert_eq!(held, vec![rotated]);
    }
}
