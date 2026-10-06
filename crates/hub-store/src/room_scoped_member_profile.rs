//! Redacted member profiles for the scoped protocol (plan slice S47b, ADR
//! 0039): per (room, account), the newest room member profile card this
//! device verified, as its signer device signed it, and since
//! P-PRESENCE-SCALE the names row beside it: what the card names -- profile
//! revision, display name and photo -- so a member list reads no signed
//! card ([`RoomScopedMemberName`]).
//!
//! `hub-app`'s member profile exchange is the only writer: it puts a card
//! only after checking its signature against the exact manifest it names and
//! its author's current membership, deletes a member's rows on its removal
//! and a Space's rows as this device leaves it, reads a Space's names to
//! name its members, and reads named members' cards to serve them to peers
//! that ask. These tables check only a card's shape, never its signature or
//! membership, and enforce on their own that a row's card names the row's
//! room and account and that a row yields only to a card of a higher profile
//! revision, or (plan slice FF1) of the same revision with another friend
//! code, issued later ([`RoomScopedMemberProfilePut`]): a member's shown name
//! never goes back, and a new or rotated friend code reaches the Space
//! without a rename. A card and its names row are written and deleted in one
//! transaction.
//!
//! A put is committed without waiting for the disk (redb's
//! `Durability::None`), riding the next immediately durable commit to this
//! store: a crash that loses one only shows the older name until the member
//! is heard from again. A delete waits for the disk.
//!
//! P-NO-CAPS D4: the cards are a cache, never refused. Once they reach
//! [`ROOM_SCOPED_MEMBER_PROFILE_CACHE_ROWS`], a new card evicts the
//! [`EVICTION_BATCH`] oldest by issue time first -- one scan per batch, so
//! about one row read per card stored -- and the member's devices send them
//! again when asked. A row that does not decode is skipped by every read and
//! replaced by the next card of its member; nothing scans the tables at open.

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{AccountId, CiphertextBlobHash, RoomId},
    room_member_profile_card::{MemberPhoto, RoomMemberProfileCard, RoomMemberProfileCardUnsigned},
};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use crate::{Store, StoreError, schema};

const KEY_BYTES: usize = RoomId::BYTE_LEN + AccountId::BYTE_LEN;
/// 2 since P-PRESENCE-SCALE: the card names its photo in its extension
/// region. Schema 85 dropped the rows of version 1.
const VALUE_VERSION: u16 = 2;
/// The version; the canonical signed card fills the rest of the value.
const VALUE_FIXED_BYTES: usize = size_of::<u16>();
const NAME_VALUE_VERSION: u16 = 1;
/// A names row's version, profile revision and photo flag; the photo's hash
/// and length follow when the flag is set, then the display name's UTF-8.
const NAME_FIXED_BYTES: usize = size_of::<u16>() + size_of::<u64>() + 1;
const NAME_PHOTO_BYTES: usize = 32 + size_of::<u32>();

/// The member cards this store keeps before it evicts the oldest (see the
/// module doc): the members of every Space it holds cards of, together.
pub const ROOM_SCOPED_MEMBER_PROFILE_CACHE_ROWS: usize = 65_536;

/// How many of the oldest cards one eviction drops.
const EVICTION_BATCH: usize = ROOM_SCOPED_MEMBER_PROFILE_CACHE_ROWS / 16;

/// What a put did with its card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoomScopedMemberProfilePut {
    /// The card is its member's newest: it was stored.
    Stored,
    /// The row held a card this one does not supersede: nothing changed.
    Unchanged,
}

/// P-PRESENCE-SCALE section 3: what one stored card names of its member.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomScopedMemberName {
    pub account_id: AccountId,
    pub profile_revision: u64,
    pub display_name: String,
    pub photo: Option<MemberPhoto>,
}

impl RoomScopedMemberName {
    /// What `card` names.
    #[must_use]
    pub fn of(card: &RoomMemberProfileCardUnsigned) -> Self {
        Self {
            account_id: card.account_id,
            profile_revision: card.profile_revision,
            display_name: card.display_name.as_str().to_owned(),
            photo: card.ext.photo,
        }
    }
}

impl Store {
    /// Puts `card` as its (room, account) row, with its names row,
    /// committed without waiting for the disk (see the module doc), unless
    /// the row holds a card it does not supersede. Refuses a malformed card.
    /// A new row into a full cache evicts the oldest cards first.
    pub fn put_room_scoped_member_profile(
        &self,
        card: &RoomMemberProfileCard,
    ) -> Result<RoomScopedMemberProfilePut, RoomScopedMemberProfileError> {
        let unsigned = &card.unsigned;
        let key = encode_key(unsigned.room_id, unsigned.account_id);
        let value = encode_value(card)?;
        let name = encode_name(&RoomScopedMemberName::of(unsigned));
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::None)
            .map_err(StoreError::from)?;
        let put = {
            let mut table = write
                .open_table(schema::ROOM_SCOPED_MEMBER_PROFILES)
                .map_err(StoreError::from)?;
            // A row that does not decode is replaced like a missing one.
            let held = table
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .map(|row| decode_row(key.as_slice(), row.value()).ok());
            match held {
                Some(Some(held)) if !supersedes(unsigned, &held.unsigned) => {
                    RoomScopedMemberProfilePut::Unchanged
                }
                held => {
                    let mut names = write
                        .open_table(schema::ROOM_SCOPED_MEMBER_NAMES)
                        .map_err(StoreError::from)?;
                    if held.is_none()
                        && table.len().map_err(StoreError::from)?
                            >= ROOM_SCOPED_MEMBER_PROFILE_CACHE_ROWS as u64
                    {
                        evict_oldest(&mut table, &mut names)?;
                    }
                    table
                        .insert(key.as_slice(), value.as_slice())
                        .map_err(StoreError::from)?;
                    names
                        .insert(key.as_slice(), name.as_slice())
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

    /// What every stored card of `room_id` names, in ascending account
    /// order: one prefix scan of the names rows, no card decoded. A row that
    /// does not decode is left out.
    pub fn room_scoped_member_names(
        &self,
        room_id: RoomId,
    ) -> Result<Vec<RoomScopedMemberName>, RoomScopedMemberProfileError> {
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let table = read
            .open_table(schema::ROOM_SCOPED_MEMBER_NAMES)
            .map_err(StoreError::from)?;
        let (start, end) = room_range(room_id);
        let mut names = Vec::new();
        for row in table
            .range(start.as_slice()..=end.as_slice())
            .map_err(StoreError::from)?
        {
            let (key, value) = row.map_err(StoreError::from)?;
            names.extend(decode_name(key.value(), value.value()).ok());
        }
        Ok(names)
    }

    /// The stored cards of those of `accounts` that have one in `room_id`,
    /// in the order asked: one point read each, for an answer that names its
    /// accounts. A row that does not decode is left out.
    pub fn room_scoped_member_cards(
        &self,
        room_id: RoomId,
        accounts: &[AccountId],
    ) -> Result<Vec<RoomMemberProfileCard>, RoomScopedMemberProfileError> {
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let table = read
            .open_table(schema::ROOM_SCOPED_MEMBER_PROFILES)
            .map_err(StoreError::from)?;
        let mut cards = Vec::with_capacity(accounts.len());
        for account_id in accounts {
            let key = encode_key(room_id, *account_id);
            if let Some(row) = table.get(key.as_slice()).map_err(StoreError::from)? {
                cards.extend(decode_row(key.as_slice(), row.value()).ok());
            }
        }
        Ok(cards)
    }

    /// Deletes the cards of `accounts` in `room_id`, with their names rows,
    /// waiting for the disk, as their removal asks; returns how many cards
    /// went.
    pub fn delete_room_scoped_member_profiles(
        &self,
        room_id: RoomId,
        accounts: &[AccountId],
    ) -> Result<usize, RoomScopedMemberProfileError> {
        let keys: Vec<Vec<u8>> = accounts
            .iter()
            .map(|account_id| encode_key(room_id, *account_id).to_vec())
            .collect();
        self.delete_member_rows(&keys)
    }

    /// Deletes every member's card in `room_id`, with its names row, waiting
    /// for the disk, as this device leaving the Space asks; returns how many
    /// cards went.
    pub fn clear_room_scoped_member_profiles(
        &self,
        room_id: RoomId,
    ) -> Result<usize, RoomScopedMemberProfileError> {
        let keys: Vec<Vec<u8>> = {
            let read = self.database().begin_read().map_err(StoreError::from)?;
            let table = read
                .open_table(schema::ROOM_SCOPED_MEMBER_NAMES)
                .map_err(StoreError::from)?;
            let (start, end) = room_range(room_id);
            let mut keys = Vec::new();
            for row in table
                .range(start.as_slice()..=end.as_slice())
                .map_err(StoreError::from)?
            {
                let (key, _) = row.map_err(StoreError::from)?;
                keys.push(key.value().to_vec());
            }
            keys
        };
        self.delete_member_rows(&keys)
    }

    /// Deletes the card and names rows under `keys`, waiting for the disk;
    /// returns how many cards went.
    fn delete_member_rows(&self, keys: &[Vec<u8>]) -> Result<usize, RoomScopedMemberProfileError> {
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        let deleted = {
            let mut cards = write
                .open_table(schema::ROOM_SCOPED_MEMBER_PROFILES)
                .map_err(StoreError::from)?;
            let mut names = write
                .open_table(schema::ROOM_SCOPED_MEMBER_NAMES)
                .map_err(StoreError::from)?;
            let mut deleted = 0;
            for key in keys {
                names.remove(key.as_slice()).map_err(StoreError::from)?;
                if cards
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
}

/// Drops the [`EVICTION_BATCH`] oldest cards by issue time, with their names
/// rows (see the module doc): rows that do not decode go first.
fn evict_oldest(
    cards: &mut redb::Table<&[u8], &[u8]>,
    names: &mut redb::Table<&[u8], &[u8]>,
) -> Result<(), RoomScopedMemberProfileError> {
    let mut ages: Vec<(u64, Vec<u8>)> = Vec::new();
    for row in cards.iter().map_err(StoreError::from)? {
        let (key, value) = row.map_err(StoreError::from)?;
        let issued_at_ms =
            decode_row(key.value(), value.value()).map_or(0, |card| card.unsigned.issued_at_ms);
        ages.push((issued_at_ms, key.value().to_vec()));
    }
    ages.sort_unstable();
    for (_, key) in ages.into_iter().take(EVICTION_BATCH) {
        cards.remove(key.as_slice()).map_err(StoreError::from)?;
        names.remove(key.as_slice()).map_err(StoreError::from)?;
    }
    Ok(())
}

/// Whether `card` replaces `held` (see the module doc): a higher profile
/// revision, or the same revision with another friend code, issued later.
fn supersedes(card: &RoomMemberProfileCardUnsigned, held: &RoomMemberProfileCardUnsigned) -> bool {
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

/// The first and last key of `room_id`'s rows.
fn room_range(room_id: RoomId) -> ([u8; KEY_BYTES], [u8; KEY_BYTES]) {
    (
        encode_key(room_id, AccountId::from_bytes([0; 32])),
        encode_key(room_id, AccountId::from_bytes([u8::MAX; 32])),
    )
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

fn encode_name(name: &RoomScopedMemberName) -> Vec<u8> {
    let mut value =
        Vec::with_capacity(NAME_FIXED_BYTES + NAME_PHOTO_BYTES + name.display_name.len());
    value.extend_from_slice(&NAME_VALUE_VERSION.to_be_bytes());
    value.extend_from_slice(&name.profile_revision.to_be_bytes());
    match &name.photo {
        Some(photo) => {
            value.push(1);
            value.extend_from_slice(photo.hash.as_bytes());
            value.extend_from_slice(&photo.bytes.to_be_bytes());
        }
        None => value.push(0),
    }
    value.extend_from_slice(name.display_name.as_bytes());
    value
}

/// Decodes one names row, the account read from its key.
fn decode_name(
    key: &[u8],
    value: &[u8],
) -> Result<RoomScopedMemberName, RoomScopedMemberProfileError> {
    let corrupt = || RoomScopedMemberProfileError::Corrupt;
    if key.len() != KEY_BYTES || value.len() < NAME_FIXED_BYTES {
        return Err(corrupt());
    }
    if value[..2] != NAME_VALUE_VERSION.to_be_bytes() {
        return Err(corrupt());
    }
    let profile_revision = u64::from_be_bytes(value[2..10].try_into().map_err(|_| corrupt())?);
    let (photo, rest) = match value[10] {
        0 => (None, &value[NAME_FIXED_BYTES..]),
        1 if value.len() >= NAME_FIXED_BYTES + NAME_PHOTO_BYTES => {
            let photo = &value[NAME_FIXED_BYTES..NAME_FIXED_BYTES + NAME_PHOTO_BYTES];
            let hash: [u8; 32] = photo[..32].try_into().map_err(|_| corrupt())?;
            let bytes = u32::from_be_bytes(photo[32..].try_into().map_err(|_| corrupt())?);
            (
                Some(MemberPhoto {
                    hash: CiphertextBlobHash::from_bytes(hash),
                    bytes,
                }),
                &value[NAME_FIXED_BYTES + NAME_PHOTO_BYTES..],
            )
        }
        _ => return Err(corrupt()),
    };
    let display_name = std::str::from_utf8(rest).map_err(|_| corrupt())?.to_owned();
    let account: [u8; 32] = key[RoomId::BYTE_LEN..].try_into().map_err(|_| corrupt())?;
    Ok(RoomScopedMemberName {
        account_id: AccountId::from_bytes(account),
        profile_revision,
        display_name,
        photo,
    })
}

/// Checks that every card decodes, and that every card has its names row
/// naming what it names and no names row is left without a card.
pub(crate) fn audit(database: &redb::Database) -> Result<(), StoreError> {
    let read = database.begin_read()?;
    let table = read.open_table(schema::ROOM_SCOPED_MEMBER_PROFILES)?;
    let names = read.open_table(schema::ROOM_SCOPED_MEMBER_NAMES)?;
    if names.len()? != table.len()? {
        return Err(StoreError::Corrupt(
            "room-scoped member names do not match the stored cards",
        ));
    }
    for row in table.iter()? {
        let (key, value) = row?;
        let card = decode_row(key.value(), value.value())
            .map_err(|_| StoreError::Corrupt("room-scoped member profile row is invalid"))?;
        let name = names
            .get(key.value())?
            .map(|name| decode_name(key.value(), name.value()))
            .transpose()
            .map_err(|_| StoreError::Corrupt("room-scoped member names row is invalid"))?;
        if name != Some(RoomScopedMemberName::of(&card.unsigned)) {
            return Err(StoreError::Corrupt(
                "room-scoped member names do not match the stored cards",
            ));
        }
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum RoomScopedMemberProfileError {
    #[error("room-scoped member profile card is malformed")]
    InvalidCard,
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
        room_member_profile_card::{MemberCardExt, MemberFriendCode},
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
                ext: MemberCardExt::default(),
            },
            device_signature: Ed25519Signature::from_bytes([9; 64]),
        }
    }

    fn names(store: &Store, room: u8) -> Vec<(AccountId, String)> {
        store
            .room_scoped_member_names(RoomId::from_bytes([room; 32]))
            .unwrap()
            .into_iter()
            .map(|name| (name.account_id, name.display_name))
            .collect()
    }

    /// A card and names row this version does not read are skipped by every
    /// read -- nothing scans the tables at open -- and replaced by the
    /// member's next card; readable cards stay.
    #[test]
    fn a_card_that_does_not_decode_is_skipped_and_replaced() {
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
            write
                .open_table(schema::ROOM_SCOPED_MEMBER_NAMES)
                .unwrap()
                .insert(key.as_slice(), [0_u8; 3].as_slice())
                .unwrap();
        }
        write.commit().unwrap();
        drop(database);

        let store = Store::open(Some(temp.path())).unwrap();
        assert_eq!(
            names(&store, 1),
            vec![(AccountId::from_bytes([3; 32]), "Ada".to_owned())]
        );
        let room = RoomId::from_bytes([1; 32]);
        let skipped = AccountId::from_bytes([7; 32]);
        assert!(
            store
                .room_scoped_member_cards(room, &[skipped])
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            store
                .put_room_scoped_member_profile(&card(1, 7, 1, "New"))
                .unwrap(),
            RoomScopedMemberProfilePut::Stored
        );
        assert_eq!(names(&store, 1).len(), 2);
    }

    /// P-NO-CAPS D4: a full cache evicts its oldest cards, by issue time,
    /// instead of refusing a new one.
    #[test]
    fn card_table_evicts_oldest_instead_of_refusing() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let oldest = card(1, 3, 1, "Oldest");
        store.put_room_scoped_member_profile(&oldest).unwrap();
        // Fills the cache with newer cards, written straight to the tables.
        let write = store.database().begin_write().unwrap();
        {
            let mut cards = write
                .open_table(schema::ROOM_SCOPED_MEMBER_PROFILES)
                .unwrap();
            let mut names = write.open_table(schema::ROOM_SCOPED_MEMBER_NAMES).unwrap();
            for index in 1..ROOM_SCOPED_MEMBER_PROFILE_CACHE_ROWS {
                let mut filler = card(2, 3, 1, "Filler");
                let mut account = [0_u8; 32];
                account[..8].copy_from_slice(&(index as u64).to_be_bytes());
                account[31] = 1;
                filler.unsigned.account_id = AccountId::from_bytes(account);
                filler.unsigned.issued_at_ms = oldest.unsigned.issued_at_ms + 1;
                let key = encode_key(filler.unsigned.room_id, filler.unsigned.account_id);
                cards
                    .insert(key.as_slice(), encode_value(&filler).unwrap().as_slice())
                    .unwrap();
                names
                    .insert(
                        key.as_slice(),
                        encode_name(&RoomScopedMemberName::of(&filler.unsigned)).as_slice(),
                    )
                    .unwrap();
            }
        }
        write.commit().unwrap();

        assert_eq!(
            store
                .put_room_scoped_member_profile(&card(1, 4, 1, "Newcomer"))
                .unwrap(),
            RoomScopedMemberProfilePut::Stored
        );
        let shown = names(&store, 1);
        assert_eq!(
            shown,
            vec![(AccountId::from_bytes([4; 32]), "Newcomer".to_owned())],
            "the oldest card went, the new one stayed"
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
        // Cards read by their Space and accounts, in the order asked.
        let room = RoomId::from_bytes([1; 32]);
        assert_eq!(
            store
                .room_scoped_member_cards(room, &[AccountId::from_bytes([4; 32]), account])
                .unwrap(),
            vec![card(1, 3, 3, "Ada Lovelace")]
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

    /// P-PRESENCE-SCALE section 3: a new card rewrites its own names row in
    /// place, photo included; no other row moves.
    #[test]
    fn new_card_updates_one_names_row() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        for account in [3, 4, 5] {
            store
                .put_room_scoped_member_profile(&card(1, account, 1, "Member"))
                .unwrap();
        }
        let before = store
            .room_scoped_member_names(RoomId::from_bytes([1; 32]))
            .unwrap();
        let photo = MemberPhoto {
            hash: CiphertextBlobHash::from_bytes([0x70; 32]),
            bytes: 1_234,
        };
        let mut pictured = card(1, 4, 2, "Grace");
        pictured.unsigned.ext.photo = Some(photo);
        store.put_room_scoped_member_profile(&pictured).unwrap();
        let after = store
            .room_scoped_member_names(RoomId::from_bytes([1; 32]))
            .unwrap();
        assert_eq!(after.len(), 3);
        assert_eq!(after[0], before[0]);
        assert_eq!(after[2], before[2]);
        assert_eq!(
            after[1],
            RoomScopedMemberName {
                account_id: AccountId::from_bytes([4; 32]),
                profile_revision: 2,
                display_name: "Grace".to_owned(),
                photo: Some(photo),
            }
        );
        drop(store);
        // The audit at the next open finds every names row matching its card.
        Store::open(Some(temp.path())).unwrap();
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

    /// P-PRESENCE-SCALE: schema 85 drops the cached cards and last-seen rows,
    /// whose shapes changed, adds the names table and keeps every other row.
    #[test]
    fn schema_84_store_drops_cached_cards_and_last_seen_and_keeps_the_rest() {
        let temp = tempfile::tempdir().unwrap();
        let room = RoomId::from_bytes([1; 32]);
        let other_key = [7_u8; 8];
        {
            let store = Store::open(Some(temp.path())).unwrap();
            store
                .put_room_scoped_member_profile(&card(1, 3, 2, "Ada"))
                .unwrap();
        }
        let database = redb::Database::open(temp.path().join("hub.redb")).unwrap();
        let write = database.begin_write().unwrap();
        crate::schema_init::rewind_in_write(&write, 84);
        write
            .open_table(schema::ROOM_SCOPED_LAST_SEEN)
            .unwrap()
            .insert([1_u8; 64].as_slice(), [2_u8; 4].as_slice())
            .unwrap();
        write
            .open_table(schema::ROOM_SCOPED_READ_MARKERS)
            .unwrap()
            .insert(other_key.as_slice(), [3_u8; 4].as_slice())
            .unwrap();
        write.commit().unwrap();
        drop(database);

        let store = Store::open(Some(temp.path())).unwrap();
        assert_eq!(
            store.schema_version().unwrap(),
            crate::CURRENT_SCHEMA_VERSION
        );
        assert!(store.room_scoped_member_names(room).unwrap().is_empty());
        assert!(
            store
                .room_scoped_member_cards(room, &[AccountId::from_bytes([3; 32])])
                .unwrap()
                .is_empty()
        );
        let path = store.database_path();
        drop(store);
        let database = redb::Database::open(&path).unwrap();
        let read = database.begin_read().unwrap();
        assert_eq!(
            read.open_table(schema::ROOM_SCOPED_LAST_SEEN)
                .unwrap()
                .len()
                .unwrap(),
            0
        );
        assert!(
            read.open_table(schema::ROOM_SCOPED_READ_MARKERS)
                .unwrap()
                .get(other_key.as_slice())
                .unwrap()
                .is_some()
        );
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
            .room_scoped_member_cards(
                RoomId::from_bytes([1; 32]),
                &[AccountId::from_bytes([3; 32])],
            )
            .unwrap();
        assert_eq!(held, vec![rotated]);
    }
}
