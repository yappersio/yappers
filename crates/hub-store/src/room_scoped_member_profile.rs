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
//! room and account and that a row yields only to a card of a newer manifest
//! generation, or within one generation a higher profile revision
//! ([`RoomScopedMemberProfilePut`]): a member's shown name never
//! goes back, and re-greetings never ripple through a Space. Two cards of one
//! generation and revision that name different things (concurrent profile
//! edits on the member's devices) settle on the one whose names row sorts
//! last, whatever order they arrive in, so every device shows the same name
//! and photo. A card and its names row are written and deleted in one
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
//! replaced by the next card of its member. The deferred checks after open read the cards in
//! full only when a full pass is due (`store_health`).

use hub_core::{
    bot_commands::BotCommandsRef,
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{AccountId, CiphertextBlobHash, RoomId},
    room_member_profile_card::{
        MemberInvite, MemberPhoto, RoomMemberProfileCard, RoomMemberProfileCardUnsigned,
    },
};
use std::ops::Bound;

use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};

use crate::{Store, StoreError, schema};

const KEY_BYTES: usize = RoomId::BYTE_LEN + AccountId::BYTE_LEN;
/// The baseline layout: the card names its photo in its extension region. A future change
/// keeps a reader for every shipped version or migrates the rows in the schema ladder.
const VALUE_VERSION: u16 = 1;
/// The version; the canonical signed card fills the rest of the value.
const VALUE_FIXED_BYTES: usize = size_of::<u16>();
const NAME_VALUE_VERSION: u16 = 1;
/// A names row's version, manifest generation, profile revision and photo
/// flag; the photo's hash and length follow when the photo flag is set, then
/// the invite flag, its seal time and code when set, then the bot flags (bit 0
/// automated, bit 1 AI-operated, which needs bit 0: 0, 1 or 3), then the command list flag, its hash and length when set, then
/// the display name's UTF-8.
const NAME_FIXED_BYTES: usize = size_of::<u16>() + size_of::<u32>() + size_of::<u64>() + 1;
const NAME_PHOTO_BYTES: usize = 32 + size_of::<u32>();
const NAME_INVITE_BYTES: usize = size_of::<u64>() + 16;
const NAME_COMMANDS_BYTES: usize = 32 + size_of::<u32>();
const NAME_MIN_BYTES: usize = NAME_FIXED_BYTES + 3;

/// The member cards this store keeps before it evicts the oldest (see the
/// module doc): the members of every Space it holds cards of, together.
pub const ROOM_SCOPED_MEMBER_PROFILE_CACHE_ROWS: usize = 65_536;

/// How many of the oldest cards one eviction drops.
const EVICTION_BATCH: usize = ROOM_SCOPED_MEMBER_PROFILE_CACHE_ROWS / 16;

/// What a put did with its card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoomScopedMemberProfilePut {
    /// The card is its member's newest: it was stored with a new
    /// `(generation, revision)`.
    Stored,
    /// The card names the same `(generation, revision)` but a newer invite
    /// seal: it was stored for its invite alone. Nothing shown changed, so it
    /// is neither forwarded nor invalidated.
    StoredInviteOnly,
    /// The row held a card this one does not supersede: nothing changed.
    Unchanged,
}

/// What [`Store::put_room_scoped_member_profiles`] did with a batch.
#[derive(Debug)]
pub struct RoomScopedMemberProfilePuts {
    /// One outcome per card, in order.
    pub outcomes: Vec<Result<RoomScopedMemberProfilePut, RoomScopedMemberProfileError>>,
    /// Owner decision 2026-10-24: of each stored card that replaced one
    /// naming another photo, or a photo where the new one names none, its
    /// member and the photo no longer named in this Space. A card the cache
    /// evicted names its photo here too.
    pub replaced_photos: Vec<(AccountId, MemberPhoto)>,
    /// The same for a bot's command list: of each stored card that replaced
    /// one naming another list, or that the cache evicted, its member and the
    /// list no longer named in this Space.
    pub replaced_commands: Vec<(AccountId, BotCommandsRef)>,
}

/// P-PRESENCE-SCALE section 3: what one stored card names of its member.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomScopedMemberName {
    pub account_id: AccountId,
    pub manifest_generation: u32,
    pub profile_revision: u64,
    pub display_name: String,
    pub photo: Option<MemberPhoto>,
    /// #150: the member code on the stored card, if it carries one.
    pub invite: Option<MemberInvite>,
    /// The card declares the account automated (a bot).
    pub automated: bool,
    /// The card declares the bot AI-operated (docs/design/bot-mcp.md 5.8); only with `automated`.
    pub ai_operated: bool,
    /// The bot's command list the card names, which members fetch by hash.
    pub commands: Option<BotCommandsRef>,
}

impl RoomScopedMemberName {
    /// What `card` names.
    #[must_use]
    pub fn of(card: &RoomMemberProfileCardUnsigned) -> Self {
        Self {
            account_id: card.account_id,
            manifest_generation: card.manifest_generation,
            profile_revision: card.profile_revision,
            display_name: card.display_name.as_str().to_owned(),
            photo: card.ext.photo,
            invite: card.ext.invite,
            automated: card.ext.automated == Some(true),
            ai_operated: card.ext.ai_operated == Some(true),
            commands: card.ext.commands,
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
        self.put_room_scoped_member_profiles(&[card])?
            .outcomes
            .pop()
            .expect("one outcome per card")
    }

    /// [`Self::put_room_scoped_member_profile`] for every card of a received batch, in one
    /// write transaction, so a greeting burst in a large Space costs one commit. Each card has
    /// its own outcome: a malformed card is refused alone. Names the photos the
    /// stored cards stopped naming.
    pub fn put_room_scoped_member_profiles(
        &self,
        cards: &[&RoomMemberProfileCard],
    ) -> Result<RoomScopedMemberProfilePuts, RoomScopedMemberProfileError> {
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::None)?;
        let mut outcomes = Vec::with_capacity(cards.len());
        let mut replaced_photos = Vec::new();
        let mut replaced_commands = Vec::new();
        {
            let mut table = write.open_table(schema::ROOM_SCOPED_MEMBER_PROFILES)?;
            let mut names = write.open_table(schema::ROOM_SCOPED_MEMBER_NAMES)?;
            for card in cards {
                let unsigned = &card.unsigned;
                let key = encode_key(unsigned.room_id, unsigned.account_id);
                let value = match encode_value(card) {
                    Ok(value) => value,
                    Err(error) => {
                        outcomes.push(Err(error));
                        continue;
                    }
                };
                let name = encode_name(&RoomScopedMemberName::of(unsigned));
                // A row that does not decode is replaced like a missing one.
                let held = table
                    .get(key.as_slice())?
                    .map(|row| decode_row(key.as_slice(), row.value()).ok());
                let put = match held {
                    Some(Some(held)) => {
                        let put = classify(unsigned, &held.unsigned);
                        if put == RoomScopedMemberProfilePut::Unchanged {
                            put
                        } else {
                            table.insert(key.as_slice(), value.as_slice())?;
                            names.insert(key.as_slice(), name.as_slice())?;
                            if put == RoomScopedMemberProfilePut::Stored
                                && let Some(old) = held.unsigned.ext.photo
                                && unsigned.ext.photo.is_none_or(|new| new.hash != old.hash)
                            {
                                replaced_photos.push((unsigned.account_id, old));
                            }
                            if put == RoomScopedMemberProfilePut::Stored
                                && let Some(old) = held.unsigned.ext.commands
                                && unsigned.ext.commands.is_none_or(|new| new.hash != old.hash)
                            {
                                replaced_commands.push((unsigned.account_id, old));
                            }
                            put
                        }
                    }
                    held => {
                        if held.is_none()
                            && table.len()? >= ROOM_SCOPED_MEMBER_PROFILE_CACHE_ROWS as u64
                        {
                            for evicted in evict_oldest(&mut table, &mut names)? {
                                if let Some(photo) = evicted.ext.photo {
                                    replaced_photos.push((evicted.account_id, photo));
                                }
                                if let Some(commands) = evicted.ext.commands {
                                    replaced_commands.push((evicted.account_id, commands));
                                }
                            }
                        }
                        table.insert(key.as_slice(), value.as_slice())?;
                        names.insert(key.as_slice(), name.as_slice())?;
                        RoomScopedMemberProfilePut::Stored
                    }
                };
                outcomes.push(Ok(put));
            }
        }
        if outcomes.iter().any(|outcome| {
            matches!(
                outcome,
                Ok(RoomScopedMemberProfilePut::Stored
                    | RoomScopedMemberProfilePut::StoredInviteOnly)
            )
        }) {
            write.commit()?;
        }
        Ok(RoomScopedMemberProfilePuts {
            outcomes,
            replaced_photos,
            replaced_commands,
        })
    }

    /// Owner decision 2026-10-24: whether a stored card of `account_id` in
    /// any Space names the photo `hash`: one point read per Space with cards,
    /// no card decoded.
    pub fn room_scoped_member_photo_named(
        &self,
        account_id: AccountId,
        hash: CiphertextBlobHash,
    ) -> Result<bool, RoomScopedMemberProfileError> {
        self.room_scoped_member_names_any(account_id, |name| {
            name.photo.is_some_and(|photo| photo.hash == hash)
        })
    }

    /// Whether a stored card of `account_id` in any Space names the bot
    /// command list `hash`, read as [`Self::room_scoped_member_photo_named`].
    pub fn room_scoped_member_commands_named(
        &self,
        account_id: AccountId,
        hash: CiphertextBlobHash,
    ) -> Result<bool, RoomScopedMemberProfileError> {
        self.room_scoped_member_names_any(account_id, |name| {
            name.commands.is_some_and(|commands| commands.hash == hash)
        })
    }

    /// Whether `names` holds for a stored card of `account_id` in any Space:
    /// one point read per Space with cards, no card decoded.
    fn room_scoped_member_names_any(
        &self,
        account_id: AccountId,
        names: impl Fn(&RoomScopedMemberName) -> bool,
    ) -> Result<bool, RoomScopedMemberProfileError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_MEMBER_NAMES)?;
        let mut after: Option<[u8; KEY_BYTES]> = None;
        loop {
            let first = match &after {
                Some(after) => table
                    .range::<&[u8]>((Bound::Excluded(after.as_slice()), Bound::Unbounded))?
                    .next(),
                None => table.iter()?.next(),
            };
            let Some(row) = first else {
                return Ok(false);
            };
            let (key, _) = row?;
            let room: [u8; RoomId::BYTE_LEN] = key.value()[..RoomId::BYTE_LEN]
                .try_into()
                .map_err(|_| RoomScopedMemberProfileError::Corrupt)?;
            let room_id = RoomId::from_bytes(room);
            let own = encode_key(room_id, account_id);
            if let Some(value) = table.get(own.as_slice())?
                && decode_name(own.as_slice(), value.value()).is_ok_and(|name| names(&name))
            {
                return Ok(true);
            }
            after = Some(room_range(room_id).1);
        }
    }

    /// What every stored card of `room_id` names, in ascending account
    /// order: one prefix scan of the names rows, no card decoded. A row that
    /// does not decode is left out.
    pub fn room_scoped_member_names(
        &self,
        room_id: RoomId,
    ) -> Result<Vec<RoomScopedMemberName>, RoomScopedMemberProfileError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_MEMBER_NAMES)?;
        let (start, end) = room_range(room_id);
        let mut names = Vec::new();
        for row in table.range(start.as_slice()..=end.as_slice())? {
            let (key, value) = row?;
            names.extend(decode_name(key.value(), value.value()).ok());
        }
        Ok(names)
    }

    /// #150: the member code on the stored card of `account_id` in `room_id`,
    /// if it carries one. One point read of the names row.
    pub fn room_scoped_member_invite(
        &self,
        room_id: RoomId,
        account_id: AccountId,
    ) -> Result<Option<MemberInvite>, RoomScopedMemberProfileError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_MEMBER_NAMES)?;
        let key = encode_key(room_id, account_id);
        Ok(table
            .get(key.as_slice())?
            .and_then(|row| decode_name(key.as_slice(), row.value()).ok())
            .and_then(|name| name.invite))
    }

    /// The stored cards of those of `accounts` that have one in `room_id`,
    /// in the order asked: one point read each, for an answer that names its
    /// accounts. A row that does not decode is left out.
    pub fn room_scoped_member_cards(
        &self,
        room_id: RoomId,
        accounts: &[AccountId],
    ) -> Result<Vec<RoomMemberProfileCard>, RoomScopedMemberProfileError> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::ROOM_SCOPED_MEMBER_PROFILES)?;
        let mut cards = Vec::with_capacity(accounts.len());
        for account_id in accounts {
            let key = encode_key(room_id, *account_id);
            if let Some(row) = table.get(key.as_slice())? {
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
            let read = self.database().begin_read()?;
            let table = read.open_table(schema::ROOM_SCOPED_MEMBER_NAMES)?;
            let (start, end) = room_range(room_id);
            let mut keys = Vec::new();
            for row in table.range(start.as_slice()..=end.as_slice())? {
                let (key, _) = row?;
                keys.push(key.value().to_vec());
            }
            keys
        };
        self.delete_member_rows(&keys)
    }

    /// Deletes the card and names rows under `keys`, waiting for the disk;
    /// returns how many cards went.
    fn delete_member_rows(&self, keys: &[Vec<u8>]) -> Result<usize, RoomScopedMemberProfileError> {
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        let deleted = {
            let mut cards = write.open_table(schema::ROOM_SCOPED_MEMBER_PROFILES)?;
            let mut names = write.open_table(schema::ROOM_SCOPED_MEMBER_NAMES)?;
            let mut deleted = 0;
            for key in keys {
                names.remove(key.as_slice())?;
                if cards.remove(key.as_slice())?.is_some() {
                    deleted += 1;
                }
            }
            deleted
        };
        if deleted != 0 {
            write.commit()?;
        }
        Ok(deleted)
    }
}

/// Drops the [`EVICTION_BATCH`] oldest cards by issue time, with their names
/// rows (see the module doc): rows that do not decode go first. Returns the
/// evicted cards that decoded, so the blobs they named can be released.
fn evict_oldest(
    cards: &mut redb::Table<&[u8], &[u8]>,
    names: &mut redb::Table<&[u8], &[u8]>,
) -> Result<Vec<RoomMemberProfileCardUnsigned>, RoomScopedMemberProfileError> {
    let mut ages: Vec<(u64, Vec<u8>)> = Vec::new();
    for row in cards.iter()? {
        let (key, value) = row?;
        let issued_at_ms =
            decode_row(key.value(), value.value()).map_or(0, |card| card.unsigned.issued_at_ms);
        ages.push((issued_at_ms, key.value().to_vec()));
    }
    ages.sort_unstable();
    let mut evicted = Vec::new();
    for (_, key) in ages.into_iter().take(EVICTION_BATCH) {
        if let Some(row) = cards.remove(key.as_slice())?
            && let Ok(card) = decode_row(key.as_slice(), row.value())
        {
            evicted.push(card.unsigned);
        }
        names.remove(key.as_slice())?;
    }
    Ok(evicted)
}

/// What `card` does to `held` (see the module doc): #150 orders cards by
/// `(manifest_generation, profile_revision, invite.sealed_at_ms)`, an absent
/// invite counting as 0, compared lexicographically. A card of a lower
/// manifest generation never replaces its member's card, whatever its
/// revision or invite seal. A card newer on generation, or within one on
/// revision, is `Stored`; one newer only on the invite seal is
/// `StoredInviteOnly`. At an equal triple the names row that sorts after the
/// held one's wins, the total order that settles concurrent profile edits,
/// and a card naming the same as the held one (a re-greeting) never replaces
/// it.
fn classify(
    card: &RoomMemberProfileCardUnsigned,
    held: &RoomMemberProfileCardUnsigned,
) -> RoomScopedMemberProfilePut {
    let sealed = |card: &RoomMemberProfileCardUnsigned| {
        card.ext.invite.map_or(0, |invite| invite.sealed_at_ms)
    };
    match (
        card.manifest_generation.cmp(&held.manifest_generation),
        card.profile_revision.cmp(&held.profile_revision),
        sealed(card).cmp(&sealed(held)),
    ) {
        (std::cmp::Ordering::Less, _, _)
        | (std::cmp::Ordering::Equal, std::cmp::Ordering::Less, _)
        | (std::cmp::Ordering::Equal, std::cmp::Ordering::Equal, std::cmp::Ordering::Less) => {
            RoomScopedMemberProfilePut::Unchanged
        }
        (std::cmp::Ordering::Greater, _, _)
        | (std::cmp::Ordering::Equal, std::cmp::Ordering::Greater, _) => {
            RoomScopedMemberProfilePut::Stored
        }
        (std::cmp::Ordering::Equal, std::cmp::Ordering::Equal, std::cmp::Ordering::Greater) => {
            if card.display_name != held.display_name || card.ext.photo != held.ext.photo {
                RoomScopedMemberProfilePut::Stored
            } else {
                RoomScopedMemberProfilePut::StoredInviteOnly
            }
        }
        (std::cmp::Ordering::Equal, std::cmp::Ordering::Equal, std::cmp::Ordering::Equal) => {
            if encode_name(&RoomScopedMemberName::of(card))
                > encode_name(&RoomScopedMemberName::of(held))
            {
                RoomScopedMemberProfilePut::Stored
            } else {
                RoomScopedMemberProfilePut::Unchanged
            }
        }
    }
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
    let mut value = Vec::with_capacity(
        NAME_FIXED_BYTES + NAME_PHOTO_BYTES + NAME_INVITE_BYTES + name.display_name.len(),
    );
    value.extend_from_slice(&NAME_VALUE_VERSION.to_be_bytes());
    value.extend_from_slice(&name.manifest_generation.to_be_bytes());
    value.extend_from_slice(&name.profile_revision.to_be_bytes());
    match &name.photo {
        Some(photo) => {
            value.push(1);
            value.extend_from_slice(photo.hash.as_bytes());
            value.extend_from_slice(&photo.bytes.to_be_bytes());
        }
        None => value.push(0),
    }
    match &name.invite {
        Some(invite) => {
            value.push(1);
            value.extend_from_slice(&invite.sealed_at_ms.to_be_bytes());
            value.extend_from_slice(&invite.code);
        }
        None => value.push(0),
    }
    value.push(u8::from(name.automated) | (u8::from(name.automated && name.ai_operated) << 1));
    match &name.commands {
        Some(commands) => {
            value.push(1);
            value.extend_from_slice(commands.hash.as_bytes());
            value.extend_from_slice(&commands.bytes.to_be_bytes());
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
    if key.len() != KEY_BYTES || value.len() < NAME_MIN_BYTES {
        return Err(corrupt());
    }
    if value[..2] != NAME_VALUE_VERSION.to_be_bytes() {
        return Err(corrupt());
    }
    let manifest_generation = u32::from_be_bytes(value[2..6].try_into().map_err(|_| corrupt())?);
    let profile_revision = u64::from_be_bytes(value[6..14].try_into().map_err(|_| corrupt())?);
    let (photo, rest) = match value[14] {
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
    let (invite, rest) = match rest.first() {
        Some(0) => (None, &rest[1..]),
        Some(1) if rest.len() > NAME_INVITE_BYTES => {
            let sealed_at_ms = u64::from_be_bytes(rest[1..9].try_into().map_err(|_| corrupt())?);
            let code: [u8; 16] = rest[9..25].try_into().map_err(|_| corrupt())?;
            (
                Some(MemberInvite { sealed_at_ms, code }),
                &rest[1 + NAME_INVITE_BYTES..],
            )
        }
        _ => return Err(corrupt()),
    };
    let ((automated, ai_operated), rest) = match rest.split_first() {
        Some((0, rest)) => ((false, false), rest),
        Some((1, rest)) => ((true, false), rest),
        Some((3, rest)) => ((true, true), rest),
        _ => return Err(corrupt()),
    };
    let (commands, rest) = match rest.split_first() {
        Some((0, rest)) => (None, rest),
        Some((1, rest)) if rest.len() > NAME_COMMANDS_BYTES => {
            let hash: [u8; 32] = rest[..32].try_into().map_err(|_| corrupt())?;
            let bytes = u32::from_be_bytes(rest[32..36].try_into().map_err(|_| corrupt())?);
            (
                Some(BotCommandsRef {
                    hash: CiphertextBlobHash::from_bytes(hash),
                    bytes,
                }),
                &rest[NAME_COMMANDS_BYTES..],
            )
        }
        _ => return Err(corrupt()),
    };
    let display_name = std::str::from_utf8(rest).map_err(|_| corrupt())?.to_owned();
    let account: [u8; 32] = key[RoomId::BYTE_LEN..].try_into().map_err(|_| corrupt())?;
    Ok(RoomScopedMemberName {
        account_id: AccountId::from_bytes(account),
        manifest_generation,
        profile_revision,
        display_name,
        photo,
        invite,
        automated,
        ai_operated,
        commands,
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

store_error_from_redb!(RoomScopedMemberProfileError);

#[cfg(test)]
mod tests {
    use hub_core::{
        domain::ProfileDisplayName,
        ids::{DeviceId, ManifestId},
        limits::MAX_JS_SAFE_INTEGER,
        room_member_profile_card::MemberCardExt,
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
                ext: MemberCardExt::default(),
            },
            device_signature: Ed25519Signature::from_bytes([9; 64]),
        }
    }

    /// #150: a card with `sealed_at_ms`'s member invite and code byte.
    fn card_with_invite(
        room: u8,
        account: u8,
        revision: u64,
        sealed_at_ms: u64,
    ) -> RoomMemberProfileCard {
        let mut card = card(room, account, revision, "Ada");
        card.unsigned.ext.invite = Some(MemberInvite {
            sealed_at_ms,
            code: [0x11; 16],
        });
        card
    }

    fn card_of_generation(
        room: u8,
        account: u8,
        generation: u32,
        revision: u64,
        name: &str,
    ) -> RoomMemberProfileCard {
        let mut card = card(room, account, revision, name);
        card.unsigned.manifest_generation = generation;
        card
    }

    fn names(store: &Store, room: u8) -> Vec<(AccountId, String)> {
        store
            .room_scoped_member_names(RoomId::from_bytes([room; 32]))
            .unwrap()
            .into_iter()
            .map(|name| (name.account_id, name.display_name))
            .collect()
    }

    /// docs/design/bot-mcp.md 5.8: a names row keeps a bot's automated and AI-operated flags in
    /// one byte (0, 1 or 3); a lone AI-operated bit is no row this store wrote.
    #[test]
    fn a_names_row_keeps_the_bot_flags() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let mut bot = card(1, 3, 1, "Helper");
        bot.unsigned.ext.automated = Some(true);
        let mut operated = card(1, 4, 1, "Agent");
        operated.unsigned.ext.automated = Some(true);
        operated.unsigned.ext.ai_operated = Some(true);
        for card in [&card(1, 2, 1, "Ada"), &bot, &operated] {
            store.put_room_scoped_member_profile(card).unwrap();
        }
        let flags = store
            .room_scoped_member_names(RoomId::from_bytes([1; 32]))
            .unwrap()
            .into_iter()
            .map(|name| (name.display_name, name.automated, name.ai_operated))
            .collect::<Vec<_>>();
        assert_eq!(
            flags,
            [
                ("Ada".to_owned(), false, false),
                ("Helper".to_owned(), true, false),
                ("Agent".to_owned(), true, true),
            ]
        );
        let mut value = encode_name(&RoomScopedMemberName::of(&operated.unsigned));
        let key = encode_key(RoomId::from_bytes([1; 32]), AccountId::from_bytes([4; 32]));
        assert!(decode_name(&key, &value).unwrap().ai_operated);
        let flag = NAME_FIXED_BYTES + 1;
        assert_eq!(value[flag], 3);
        value[flag] = 2;
        assert!(decode_name(&key, &value).is_err());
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
        let database = crate::open_database_file(&path, false).unwrap();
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
    fn a_member_card_under_a_newer_manifest_generation_replaces_a_higher_revision() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let account = AccountId::from_bytes([3; 32]);
        assert_eq!(
            store
                .put_room_scoped_member_profile(&card_of_generation(
                    1,
                    3,
                    1,
                    MAX_JS_SAFE_INTEGER,
                    "Ada"
                ))
                .unwrap(),
            RoomScopedMemberProfilePut::Stored
        );

        let proposed = card_of_generation(1, 3, 2, 5, "Grace");
        assert_eq!(
            store.put_room_scoped_member_profile(&proposed).unwrap(),
            RoomScopedMemberProfilePut::Stored
        );
        assert_eq!(names(&store, 1), vec![(account, "Grace".to_owned())]);
        assert_eq!(
            store
                .room_scoped_member_cards(RoomId::from_bytes([1; 32]), &[account])
                .unwrap(),
            vec![proposed]
        );
    }

    /// A card of an older manifest generation never replaces the held one,
    /// even when it carries a higher revision and a newer invite seal: both
    /// arrival orders end on the card of the newer generation.
    #[test]
    fn a_member_card_under_an_older_manifest_generation_never_replaces() {
        let account = AccountId::from_bytes([3; 32]);
        let room = RoomId::from_bytes([1; 32]);
        let mut older = card_with_invite(1, 3, MAX_JS_SAFE_INTEGER, 900);
        older.unsigned.manifest_generation = 1;
        let mut newer = card_with_invite(1, 3, 1, 100);
        newer.unsigned.manifest_generation = 2;

        for (first, second, second_outcome) in [
            (&older, &newer, RoomScopedMemberProfilePut::Stored),
            (&newer, &older, RoomScopedMemberProfilePut::Unchanged),
        ] {
            let temp = tempfile::tempdir().unwrap();
            let store = Store::open(Some(temp.path())).unwrap();
            assert_eq!(
                store.put_room_scoped_member_profile(first).unwrap(),
                RoomScopedMemberProfilePut::Stored
            );
            assert_eq!(
                store.put_room_scoped_member_profile(second).unwrap(),
                second_outcome
            );
            assert_eq!(
                store.room_scoped_member_cards(room, &[account]).unwrap(),
                vec![newer.clone()]
            );
        }
    }

    #[test]
    fn a_names_row_of_another_version_does_not_decode() {
        let source = card(1, 3, 2, "Ada");
        let name = RoomScopedMemberName::of(&source.unsigned);
        let key = encode_key(source.unsigned.room_id, name.account_id);
        let mut value = encode_name(&name);
        value[..2].copy_from_slice(&2_u16.to_be_bytes());
        assert!(matches!(
            decode_name(&key, &value),
            Err(RoomScopedMemberProfileError::Corrupt)
        ));
    }

    /// A member's shown name only moves to a higher revision.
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
        // A same-revision card that names what sorts first never moves it either.
        for stale in [card(1, 3, 1, "Old"), card(1, 3, 2, "Aa")] {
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
                manifest_generation: 1,
                profile_revision: 2,
                display_name: "Grace".to_owned(),
                photo: Some(photo),
                invite: None,
                automated: false,
                ai_operated: false,
                commands: None,
            }
        );
        drop(store);
        // The audit at the next open finds every names row matching its card.
        Store::open(Some(temp.path())).unwrap();
    }

    /// Owner decision 2026-10-24: a stored card names the photo it replaced,
    /// and the photo is still named while any Space's card of the member names it.
    #[test]
    fn a_replacing_card_names_the_photo_it_replaced() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let photo = |byte: u8| MemberPhoto {
            hash: CiphertextBlobHash::from_bytes([byte; 32]),
            bytes: 100,
        };
        let pictured = |room: u8, revision: u64, picture: Option<MemberPhoto>| {
            let mut card = card(room, 4, revision, "Grace");
            card.unsigned.ext.photo = picture;
            card
        };
        let account = AccountId::from_bytes([4; 32]);
        let put =
            |card: &RoomMemberProfileCard| store.put_room_scoped_member_profiles(&[card]).unwrap();
        assert!(
            put(&pictured(1, 1, Some(photo(1))))
                .replaced_photos
                .is_empty()
        );
        assert!(
            put(&pictured(2, 1, Some(photo(1))))
                .replaced_photos
                .is_empty()
        );
        let named = |byte: u8| {
            store
                .room_scoped_member_photo_named(account, photo(byte).hash)
                .unwrap()
        };
        assert!(named(1) && !named(2));

        // The same photo again replaces nothing; a stale card is not stored.
        assert!(
            put(&pictured(1, 2, Some(photo(1))))
                .replaced_photos
                .is_empty()
        );
        let stale = put(&pictured(1, 1, Some(photo(2))));
        assert_eq!(
            stale.outcomes[0].as_ref().unwrap(),
            &RoomScopedMemberProfilePut::Unchanged
        );
        assert!(stale.replaced_photos.is_empty());

        let replaced = put(&pictured(1, 3, Some(photo(2))));
        assert_eq!(replaced.replaced_photos, vec![(account, photo(1))]);
        assert!(named(1), "Space 2's card still names the old photo");
        assert!(named(2));
        let removed = put(&pictured(2, 2, None));
        assert_eq!(removed.replaced_photos, vec![(account, photo(1))]);
        assert!(!named(1), "no card names the old photo any more");
        assert!(
            !store
                .room_scoped_member_photo_named(AccountId::from_bytes([5; 32]), photo(2).hash)
                .unwrap(),
            "another member's cards are not this member's"
        );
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

    /// #150: a card of the same revision with a newer invite seal is stored
    /// for its invite alone; the invite read names it.
    #[test]
    fn a_card_with_a_newer_invite_replaces_one_of_the_same_revision() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let room = RoomId::from_bytes([1; 32]);
        let account = AccountId::from_bytes([3; 32]);
        assert_eq!(
            store
                .put_room_scoped_member_profile(&card_with_invite(1, 3, 2, 100))
                .unwrap(),
            RoomScopedMemberProfilePut::Stored
        );
        let newer = card_with_invite(1, 3, 2, 200);
        assert_eq!(
            store.put_room_scoped_member_profile(&newer).unwrap(),
            RoomScopedMemberProfilePut::StoredInviteOnly
        );
        assert_eq!(
            store.room_scoped_member_invite(room, account).unwrap(),
            Some(MemberInvite {
                sealed_at_ms: 200,
                code: [0x11; 16],
            })
        );
        assert_eq!(
            store.room_scoped_member_cards(room, &[account]).unwrap(),
            vec![newer]
        );
    }

    /// A same-revision card with a newer invite but another name or photo is a full store:
    /// the shown name moves and the replaced photo is released.
    #[test]
    fn a_newer_invite_with_another_name_or_photo_is_stored_in_full() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let account = AccountId::from_bytes([3; 32]);
        let old_photo = MemberPhoto {
            hash: CiphertextBlobHash::from_bytes([0x70; 32]),
            bytes: 100,
        };
        let new_photo = MemberPhoto {
            hash: CiphertextBlobHash::from_bytes([0x71; 32]),
            bytes: 100,
        };
        let mut held = card_with_invite(1, 3, 5, 100);
        held.unsigned.ext.photo = Some(old_photo);
        store.put_room_scoped_member_profile(&held).unwrap();

        let mut newer = card_with_invite(1, 3, 5, 200);
        newer.unsigned.display_name = ProfileDisplayName::new("Grace".to_owned()).unwrap();
        newer.unsigned.ext.photo = Some(new_photo);
        let put = store.put_room_scoped_member_profiles(&[&newer]).unwrap();
        assert_eq!(
            put.outcomes[0].as_ref().unwrap(),
            &RoomScopedMemberProfilePut::Stored
        );
        assert_eq!(put.replaced_photos, vec![(account, old_photo)]);
        assert_eq!(names(&store, 1), vec![(account, "Grace".to_owned())]);
        assert_eq!(
            store
                .room_scoped_member_cards(RoomId::from_bytes([1; 32]), &[account])
                .unwrap(),
            vec![newer]
        );
        assert!(
            store
                .room_scoped_member_photo_named(account, new_photo.hash)
                .unwrap()
        );
    }

    /// #150: an older or equal invite seal never replaces its card.
    #[test]
    fn a_card_with_an_older_or_equal_invite_is_not_newer() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let held = card_with_invite(1, 3, 2, 200);
        store.put_room_scoped_member_profile(&held).unwrap();
        for stale in [
            card_with_invite(1, 3, 2, 100),
            card_with_invite(1, 3, 2, 200),
        ] {
            assert_eq!(
                store.put_room_scoped_member_profile(&stale).unwrap(),
                RoomScopedMemberProfilePut::Unchanged
            );
        }
        assert_eq!(
            store
                .room_scoped_member_cards(
                    RoomId::from_bytes([1; 32]),
                    &[AccountId::from_bytes([3; 32])]
                )
                .unwrap(),
            vec![held]
        );
    }

    /// #150: a higher revision wins whatever the invite seal says.
    #[test]
    fn a_higher_revision_wins_whatever_the_invite() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        store
            .put_room_scoped_member_profile(&card_with_invite(1, 3, 2, 999))
            .unwrap();
        let higher = card_with_invite(1, 3, 3, 1);
        assert_eq!(
            store.put_room_scoped_member_profile(&higher).unwrap(),
            RoomScopedMemberProfilePut::Stored
        );
        assert_eq!(
            store
                .room_scoped_member_cards(
                    RoomId::from_bytes([1; 32]),
                    &[AccountId::from_bytes([3; 32])]
                )
                .unwrap(),
            vec![higher]
        );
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

    /// A card of the same revision never replaces the row, issued later or
    /// not, so re-greetings never ripple through a Space.
    #[test]
    fn a_card_of_the_same_revision_never_supersedes() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let held = card(1, 3, 2, "Ada");
        assert_eq!(
            store.put_room_scoped_member_profile(&held).unwrap(),
            RoomScopedMemberProfilePut::Stored
        );
        let reissued = |issued_at_ms: u64| {
            let mut card = card(1, 3, 2, "Ada");
            card.unsigned.issued_at_ms = issued_at_ms;
            card
        };
        for unchanged in [reissued(1_790_000_002_000), reissued(1_789_999_999_000)] {
            assert_eq!(
                store.put_room_scoped_member_profile(&unchanged).unwrap(),
                RoomScopedMemberProfilePut::Unchanged
            );
        }
        let cards = store
            .room_scoped_member_cards(
                RoomId::from_bytes([1; 32]),
                &[AccountId::from_bytes([3; 32])],
            )
            .unwrap();
        assert_eq!(cards, vec![held]);
    }

    /// Two cards of one revision naming different things (concurrent profile
    /// edits) end as the same stored card in either arrival order.
    #[test]
    fn same_revision_cards_settle_alike_in_either_order() {
        let with_photo = || {
            let mut card = card(1, 3, 2, "Ada");
            card.unsigned.ext.photo = Some(MemberPhoto {
                hash: CiphertextBlobHash::from_bytes([7; 32]),
                bytes: 512,
            });
            card
        };
        for (first, second) in [
            (card(1, 3, 2, "Ada"), card(1, 3, 2, "Ada L.")),
            (card(1, 3, 2, "Ada"), with_photo()),
        ] {
            let mut kept = Vec::new();
            for (a, b) in [(&first, &second), (&second, &first)] {
                let temp = tempfile::tempdir().unwrap();
                let store = Store::open(Some(temp.path())).unwrap();
                store.put_room_scoped_member_profile(a).unwrap();
                store.put_room_scoped_member_profile(b).unwrap();
                let room = RoomId::from_bytes([1; 32]);
                let cards = store
                    .room_scoped_member_cards(room, &[AccountId::from_bytes([3; 32])])
                    .unwrap();
                let names = store.room_scoped_member_names(room).unwrap();
                assert_eq!(names, vec![RoomScopedMemberName::of(&cards[0].unsigned)]);
                kept.push(cards);
            }
            assert_eq!(kept[0], kept[1]);
        }
    }
}
