//! Restore rendezvous grants (P-ACCOUNT-BACKUP, "Restore locators"; schema 122). See
//! `hub_core::restore_locator` for what a grant is.
//!
//! - `restore_rendezvous_grants_held`, keyed by the granting friend's account: the root-signed
//!   grant that friend sent the local account, verified and sealed to this device's own key
//!   (`hub_crypto::seal_rendezvous_grant`) in the commit that receipts its packet
//!   (`crate::InboxRepository::receive_restore_rendezvous_grant_with_prepared_authority`). A grant
//!   from a blocked contact is not kept, a grant of the same friend replaces it unless it is of an
//!   earlier seal generation (an owner's devices grant on their own, so an older grant can
//!   arrive last), and the grant goes once its owner is no longer an accepted, unblocked contact
//!   ([`Store::prune_restore_rendezvous_grants_held`]). This device looks a friend's restore
//!   locator up only with the grant held here.
//! - `restore_rendezvous_grants_sent`, keyed by contact account: the expiry of the grant this
//!   device queued for that contact, so a grant goes once per friendship, again before it
//!   expires, and again after the contact is forgotten and accepted anew. Two short keys beside
//!   the contact rows hold the account's current seal generation ([`SEAL_GENERATION_KEY`]) and
//!   the signed packet that parks the locator key at it ([`PARKED_PACKET_KEY`]). An unfriend or
//!   block of a granted contact moves the account to the next generation and forgets every sent
//!   row, so each remaining friend is sent a grant of the new generation
//!   ([`Store::rotate_restore_seal_generation`]). A sent row whose expiry is 0 is a contact owed a
//!   grant that a sibling may have granted already, so its departure revokes too
//!   ([`Store::note_restore_grant_holders`]). Two more short keys are flags: a revocation the
//!   record on the relays was not yet checked against ([`REVOKED_KEY`]), and the one repair of
//!   accounts whose friends may hold a sibling's older grant ([`REGRANTED_KEY`]). A build that
//!   does not know them passes over them like the other short keys.
//!
//! Each holds one row per contact under [`MAX_RESTORE_RENDEZVOUS_GRANTS`]. A row that does not
//! read back is treated as absent: at worst a grant is sent again or a lookup is skipped.

use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    account_backup::AccountBackupVersion,
    ids::{AccountId, DeviceId},
    restore_locator::{NEWEST_BACKUP_BYTES, newest_backup_bytes},
};
use hub_crypto::SealedRendezvousGrant;
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata, WriteTransaction};

use crate::{Store, StoreResult, schema};

/// Per-store cap on each table's rows: one per contact of up to four accounts' full friend lists.
///
/// bound: live -- one per live contact; freed when the contact is removed.
pub const MAX_RESTORE_RENDEZVOUS_GRANTS: usize = 4 * hub_core::limits::MAX_RELATIONSHIP_PEERS;

const HELD_VALUE_VERSION: u16 = 1;
/// version(2), holder(32), device(32), generation(4), locator key(32), expiry(8),
/// seal generation(4), the newest backup anchor (RT-12) and two sealed secrets, each an
/// encapsulated key (32) and a ciphertext (48).
const HELD_VALUE_BYTES: usize = 2 + 32 + 32 + 4 + 32 + 8 + 4 + NEWEST_BACKUP_BYTES + 2 * (32 + 48);
/// The sent table's row of the account's current seal generation (never a 32-byte contact key).
const SEAL_GENERATION_KEY: &[u8] = b"seal-generation";
/// The sent table's row of the signed packet parking the locator key at that generation.
const PARKED_PACKET_KEY: &[u8] = b"parked-packet";
/// The sent table's flag of a revocation on this device since its record was last parked.
const REVOKED_KEY: &[u8] = b"revoked-unparked";
/// The sent table's flag that every contact was owed its grant once more
/// ([`Store::owe_restore_grants_once_more`]).
const REGRANTED_KEY: &[u8] = b"regranted-1";
/// The flags' value.
const FLAG: &[u8] = &[1];
/// A sent row's expiry that is owed: due at the next grant pass.
const OWED: [u8; 8] = [0; 8];

impl Store {
    /// The sealed grant `owner` gave the local account `local`, if this store holds one.
    pub fn restore_rendezvous_grant(
        &self,
        local: AccountId,
        owner: AccountId,
    ) -> StoreResult<Option<SealedRendezvousGrant>> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::RESTORE_RENDEZVOUS_GRANTS_HELD)?;
        let Some(value) = table.get(owner.as_bytes().as_slice())? else {
            return Ok(None);
        };
        Ok(decode_held(owner, value.value()).filter(|sealed| sealed.holder == local))
    }

    /// Keeps `sealed` in place of the owner's held grant, unless that one is newer: of a later
    /// seal generation, or of the same one and expiring later. A new owner past
    /// [`MAX_RESTORE_RENDEZVOUS_GRANTS`] is not kept; returns whether it was.
    pub fn keep_restore_rendezvous_grant(
        &self,
        sealed: &SealedRendezvousGrant,
    ) -> StoreResult<bool> {
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        let kept = keep_held_grant_in_write(&write, sealed)?;
        write.commit()?;
        Ok(kept)
    }

    /// The owners of up to `limit` grants held for `local`, in key order: a network start looks
    /// each up once (#32).
    pub fn restore_rendezvous_grant_owners(
        &self,
        local: AccountId,
        limit: usize,
    ) -> StoreResult<Vec<AccountId>> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::RESTORE_RENDEZVOUS_GRANTS_HELD)?;
        let mut owners = Vec::new();
        for row in table.iter()? {
            if owners.len() >= limit {
                break;
            }
            let (key, value) = row?;
            if let Ok(bytes) = <[u8; 32]>::try_from(key.value()) {
                let owner = AccountId::from_bytes(bytes);
                if decode_held(owner, value.value()).is_some_and(|sealed| sealed.holder == local) {
                    owners.push(owner);
                }
            }
        }
        Ok(owners)
    }

    /// How many friends' grants this store holds.
    pub fn restore_rendezvous_grants_held_count(&self) -> StoreResult<u64> {
        let read = self.database().begin_read()?;
        Ok(read
            .open_table(schema::RESTORE_RENDEZVOUS_GRANTS_HELD)?
            .len()?)
    }

    /// Forgets every held grant whose owner is not in `accepted` or is blocked by `local`, and
    /// every row that does not read back; returns how many went. A store holding none reads one
    /// table length and writes nothing.
    pub fn prune_restore_rendezvous_grants_held(
        &self,
        local: AccountId,
        accepted: &BTreeSet<AccountId>,
    ) -> StoreResult<usize> {
        let owners = {
            let read = self.database().begin_read()?;
            let table = read.open_table(schema::RESTORE_RENDEZVOUS_GRANTS_HELD)?;
            if table.is_empty()? {
                return Ok(0);
            }
            let mut owners = Vec::new();
            for row in table.iter()? {
                let (key, value) = row?;
                let owner = <[u8; 32]>::try_from(key.value())
                    .ok()
                    .map(AccountId::from_bytes);
                let readable = owner
                    .and_then(|owner| decode_held(owner, value.value()))
                    .is_some_and(|sealed| sealed.holder == local);
                owners.push((key.value().to_vec(), owner, readable));
            }
            owners
        };
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        let mut forgotten = 0;
        for (key, owner, readable) in owners {
            let keep = match owner {
                Some(owner) if readable && accepted.contains(&owner) => {
                    !crate::account_blocks::is_blocked_in_write(&write, local, owner)?
                }
                _ => false,
            };
            if !keep
                && write
                    .open_table(schema::RESTORE_RENDEZVOUS_GRANTS_HELD)?
                    .remove(key.as_slice())?
                    .is_some()
            {
                forgotten += 1;
            }
        }
        if forgotten != 0 {
            write.commit()?;
        }
        Ok(forgotten)
    }

    /// Forgets the grant `owner` gave, if held; returns whether one went.
    pub fn forget_restore_rendezvous_grant(&self, owner: AccountId) -> StoreResult<bool> {
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        let removed = write
            .open_table(schema::RESTORE_RENDEZVOUS_GRANTS_HELD)?
            .remove(owner.as_bytes().as_slice())?
            .is_some();
        if removed {
            write.commit()?;
        } else {
            write.abort()?;
        }
        Ok(removed)
    }

    /// When the grant last queued for each contact expires.
    pub fn restore_rendezvous_grants_sent(&self) -> StoreResult<BTreeMap<AccountId, u64>> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::RESTORE_RENDEZVOUS_GRANTS_SENT)?;
        let mut rows = BTreeMap::new();
        for row in table.iter()? {
            let (key, value) = row?;
            let (Ok(key), Ok(value)) = (
                <[u8; 32]>::try_from(key.value()),
                <[u8; 8]>::try_from(value.value()),
            ) else {
                continue;
            };
            rows.insert(AccountId::from_bytes(key), u64::from_be_bytes(value));
        }
        Ok(rows)
    }

    /// Records that a grant expiring at `expires_at_ms` was queued for `peer`. A new row
    /// past [`MAX_RESTORE_RENDEZVOUS_GRANTS`] is refused; returns whether it was recorded.
    pub fn record_restore_rendezvous_grant_sent(
        &self,
        peer: AccountId,
        expires_at_ms: u64,
    ) -> StoreResult<bool> {
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        {
            let mut table = write.open_table(schema::RESTORE_RENDEZVOUS_GRANTS_SENT)?;
            let exists = table.get(peer.as_bytes().as_slice())?.is_some();
            if !exists && table.len()? >= MAX_RESTORE_RENDEZVOUS_GRANTS as u64 {
                return Ok(false);
            }
            table.insert(
                peer.as_bytes().as_slice(),
                expires_at_ms.to_be_bytes().as_slice(),
            )?;
        }
        write.commit()?;
        Ok(true)
    }

    /// The account's current restore seal generation (0 before any revocation).
    pub fn restore_seal_generation(&self) -> StoreResult<u32> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::RESTORE_RENDEZVOUS_GRANTS_SENT)?;
        Ok(table
            .get(SEAL_GENERATION_KEY)?
            .and_then(|value| <[u8; 4]>::try_from(value.value()).ok())
            .map_or(0, u32::from_be_bytes))
    }

    /// Revokes every grant sent so far: moves the account to the next seal generation (past an
    /// epoch's last step, the next epoch's first; see
    /// [`hub_core::restore_locator::RESTORE_SEAL_GENERATIONS`]), forgets every sent row so each remaining friend is sent a grant of the
    /// new generation, and drops the parked packet of the old one. Returns the new generation.
    pub fn rotate_restore_seal_generation(&self) -> StoreResult<u32> {
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        let next = {
            let mut table = write.open_table(schema::RESTORE_RENDEZVOUS_GRANTS_SENT)?;
            let current = table
                .get(SEAL_GENERATION_KEY)?
                .and_then(|value| <[u8; 4]>::try_from(value.value()).ok())
                .map_or(0, u32::from_be_bytes);
            // Four billion revocations is beyond any account's life; the saturation only keeps
            // the arithmetic total.
            let next = current.saturating_add(1);
            table.retain(|key, _| key == REGRANTED_KEY)?;
            table.insert(REVOKED_KEY, FLAG)?;
            table.insert(SEAL_GENERATION_KEY, next.to_be_bytes().as_slice())?;
            next
        };
        write.commit()?;
        Ok(next)
    }

    /// Raises the account's seal generation to at least `generation`, as a device restored
    /// from the words moves to a new seal epoch, or one learns the generation its siblings are
    /// at; a raise makes every sent row owed, so each friend is due a grant of the new
    /// generation while its departure still revokes, and drops the parked packet of the old
    /// one. Returns the generation now kept.
    pub fn raise_restore_seal_generation(&self, generation: u32) -> StoreResult<u32> {
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        let kept = {
            let mut table = write.open_table(schema::RESTORE_RENDEZVOUS_GRANTS_SENT)?;
            let current = table
                .get(SEAL_GENERATION_KEY)?
                .and_then(|value| <[u8; 4]>::try_from(value.value()).ok())
                .map_or(0, u32::from_be_bytes);
            if generation > current {
                owe_every_row(&mut table)?;
                table.remove(PARKED_PACKET_KEY)?;
                table.insert(SEAL_GENERATION_KEY, generation.to_be_bytes().as_slice())?;
            }
            current.max(generation)
        };
        write.commit()?;
        Ok(kept)
    }

    /// Records that each of `peers` may hold a grant of the current generation, from this
    /// device or a sibling, and is owed one: a contact without a row gets an owed one. Returns
    /// how many did; writes nothing when none is missing.
    pub fn note_restore_grant_holders(&self, peers: &[AccountId]) -> StoreResult<usize> {
        if peers.is_empty() {
            return Ok(0);
        }
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        let mut noted = 0;
        {
            let mut table = write.open_table(schema::RESTORE_RENDEZVOUS_GRANTS_SENT)?;
            for peer in peers {
                if table.len()? >= MAX_RESTORE_RENDEZVOUS_GRANTS as u64 {
                    break;
                }
                if table.get(peer.as_bytes().as_slice())?.is_none() {
                    table.insert(peer.as_bytes().as_slice(), OWED.as_slice())?;
                    noted += 1;
                }
            }
        }
        write.commit()?;
        Ok(noted)
    }

    /// Whether this device revoked its grants since its record was last parked: a sibling may
    /// have granted the departed friend at any generation up to the one the relays show.
    pub fn restore_revocation_unparked(&self) -> StoreResult<bool> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::RESTORE_RENDEZVOUS_GRANTS_SENT)?;
        Ok(table.get(REVOKED_KEY)?.is_some())
    }

    /// Owes every contact its grant once more, the first time this is called on a store: builds
    /// up to 0.0.4 let a sibling's older grant replace a newer one at the friend, and the sent
    /// row does not show it. A device that revoked grants under such a build also counts that
    /// revocation as not yet parked. Returns whether this was the first call.
    pub fn owe_restore_grants_once_more(&self) -> StoreResult<bool> {
        {
            let read = self.database().begin_read()?;
            let table = read.open_table(schema::RESTORE_RENDEZVOUS_GRANTS_SENT)?;
            if table.get(REGRANTED_KEY)?.is_some() {
                return Ok(false);
            }
        }
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        {
            let mut table = write.open_table(schema::RESTORE_RENDEZVOUS_GRANTS_SENT)?;
            let current = table
                .get(SEAL_GENERATION_KEY)?
                .and_then(|value| <[u8; 4]>::try_from(value.value()).ok())
                .map_or(0, u32::from_be_bytes);
            owe_every_row(&mut table)?;
            table.insert(REGRANTED_KEY, FLAG)?;
            if hub_core::restore_locator::restore_seal_step(current) != 0 {
                table.insert(REVOKED_KEY, FLAG)?;
            }
        }
        write.commit()?;
        Ok(true)
    }

    /// The signed packet parking the locator key at the current generation, once signed.
    pub fn restore_parked_packet(&self) -> StoreResult<Option<Vec<u8>>> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::RESTORE_RENDEZVOUS_GRANTS_SENT)?;
        Ok(table
            .get(PARKED_PACKET_KEY)?
            .map(|value| value.value().to_vec()))
    }

    /// Keeps `packet`, the signed parked record of `generation` the relays hold now, unless the
    /// account moved past that generation meanwhile; returns whether it was kept. A revocation
    /// up to that generation is parked with it.
    pub fn keep_restore_parked_packet(&self, generation: u32, packet: &[u8]) -> StoreResult<bool> {
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        let kept = {
            let mut table = write.open_table(schema::RESTORE_RENDEZVOUS_GRANTS_SENT)?;
            let current = table
                .get(SEAL_GENERATION_KEY)?
                .and_then(|value| <[u8; 4]>::try_from(value.value()).ok())
                .map_or(0, u32::from_be_bytes);
            if current == generation {
                table.insert(PARKED_PACKET_KEY, packet)?;
                table.remove(REVOKED_KEY)?;
                true
            } else {
                false
            }
        };
        write.commit()?;
        Ok(kept)
    }

    /// Forgets the sent rows of `peers`; returns how many went.
    pub fn forget_restore_rendezvous_grants_sent(&self, peers: &[AccountId]) -> StoreResult<usize> {
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        let forgotten = {
            let mut table = write.open_table(schema::RESTORE_RENDEZVOUS_GRANTS_SENT)?;
            let mut forgotten = 0;
            for peer in peers {
                if table.remove(peer.as_bytes().as_slice())?.is_some() {
                    forgotten += 1;
                }
            }
            forgotten
        };
        if forgotten != 0 {
            write.commit()?;
        }
        Ok(forgotten)
    }
}

/// Makes every contact's sent row owed, the short keys left as they are.
fn owe_every_row(table: &mut redb::Table<'_, &'static [u8], &'static [u8]>) -> StoreResult<()> {
    let peers = table
        .iter()?
        .map(|row| row.map(|(key, _)| key.value().to_vec()))
        .collect::<Result<Vec<_>, _>>()?;
    for peer in peers.iter().filter(|key| key.len() == 32) {
        table.insert(peer.as_slice(), OWED.as_slice())?;
    }
    Ok(())
}

/// Keeps `sealed` in `write` (see [`Store::keep_restore_rendezvous_grant`]).
pub(crate) fn keep_held_grant_in_write(
    write: &WriteTransaction,
    sealed: &SealedRendezvousGrant,
) -> StoreResult<bool> {
    let mut table = write.open_table(schema::RESTORE_RENDEZVOUS_GRANTS_HELD)?;
    let held = table
        .get(sealed.owner.as_bytes().as_slice())?
        .map(|value| decode_held(sealed.owner, value.value()));
    match held {
        None if table.len()? >= MAX_RESTORE_RENDEZVOUS_GRANTS as u64 => return Ok(false),
        // The owner never lowers its generation, so a lower one is an older grant arriving
        // late, or a sibling's that stayed behind. Only a grant this device can open counts.
        Some(Some(held))
            if held.holder == sealed.holder
                && held.locator_key == sealed.locator_key
                && held.device_id == sealed.device_id
                && held.device_generation == sealed.device_generation
                && (held.generation, held.expires_at_ms)
                    > (sealed.generation, sealed.expires_at_ms) =>
        {
            return Ok(false);
        }
        _ => {}
    }
    table.insert(
        sealed.owner.as_bytes().as_slice(),
        encode_held(sealed).as_slice(),
    )?;
    Ok(true)
}

fn encode_held(sealed: &SealedRendezvousGrant) -> [u8; HELD_VALUE_BYTES] {
    let mut value = [0_u8; HELD_VALUE_BYTES];
    let mut offset = 0;
    let mut put = |bytes: &[u8]| {
        value[offset..offset + bytes.len()].copy_from_slice(bytes);
        offset += bytes.len();
    };
    put(&HELD_VALUE_VERSION.to_be_bytes());
    put(sealed.holder.as_bytes());
    put(sealed.device_id.as_bytes());
    put(&sealed.device_generation.to_be_bytes());
    put(&sealed.locator_key);
    put(&sealed.expires_at_ms.to_be_bytes());
    put(&sealed.generation.to_be_bytes());
    put(&newest_backup_bytes(sealed.newest_backup));
    put(&sealed.seal_key.0);
    put(&sealed.seal_key.1);
    put(&sealed.holder_secret.0);
    put(&sealed.holder_secret.1);
    value
}

/// The row of `owner`'s grant; `None` for any other layout, such as an unsealed row an
/// unreleased build wrote.
fn decode_held(owner: AccountId, value: &[u8]) -> Option<SealedRendezvousGrant> {
    let value: &[u8; HELD_VALUE_BYTES] = value.try_into().ok()?;
    let mut offset = 0;
    let mut take = |len: usize| {
        let bytes = &value[offset..offset + len];
        offset += len;
        bytes
    };
    if u16::from_be_bytes(take(2).try_into().ok()?) != HELD_VALUE_VERSION {
        return None;
    }
    let holder = AccountId::from_bytes(take(32).try_into().ok()?);
    let device_id = DeviceId::from_bytes(take(32).try_into().ok()?);
    let device_generation = u32::from_be_bytes(take(4).try_into().ok()?);
    let locator_key = take(32).try_into().ok()?;
    let expires_at_ms = u64::from_be_bytes(take(8).try_into().ok()?);
    let generation = u32::from_be_bytes(take(4).try_into().ok()?);
    let newest_backup = decode_newest_backup(take(NEWEST_BACKUP_BYTES))?;
    let seal_key = (take(32).try_into().ok()?, take(48).try_into().ok()?);
    let holder_secret = (take(32).try_into().ok()?, take(48).try_into().ok()?);
    Some(SealedRendezvousGrant {
        owner,
        holder,
        locator_key,
        expires_at_ms,
        generation,
        newest_backup,
        device_id,
        device_generation,
        seal_key,
        holder_secret,
    })
}

/// The anchor [`newest_backup_bytes`] wrote; `None` (the outer `Option`) for any other bytes.
fn decode_newest_backup(bytes: &[u8]) -> Option<Option<AccountBackupVersion>> {
    let (presence, rest) = bytes.split_first()?;
    let (counter, author) = rest.split_at_checked(8)?;
    match *presence {
        0 if rest.iter().all(|byte| *byte == 0) => Some(None),
        1 => Some(Some(AccountBackupVersion {
            counter: u64::from_be_bytes(counter.try_into().ok()?),
            author_device_id: DeviceId::from_bytes(author.try_into().ok()?),
        })),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{
        codec::OpaqueExtensions, restore_locator::RestoreRendezvousGrant, wire::WireVersion,
    };
    use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource};

    struct Counter(u8);
    impl EntropySource for Counter {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            for byte in destination {
                self.0 = self.0.wrapping_add(1);
                *byte = self.0;
            }
            Ok(())
        }
    }

    fn grant(owner: u8, holder: u8, key: u8) -> RestoreRendezvousGrant {
        RestoreRendezvousGrant {
            version: WireVersion::new(),
            owner: AccountId::from_bytes([owner; 32]),
            holder: AccountId::from_bytes([holder; 32]),
            locator_key: [key; 32],
            seal_key: [key.wrapping_add(0x40); 32],
            holder_secret: [key.wrapping_add(0x80); 32],
            expires_at_ms: 10_000,
            generation: 0,
            newest_backup: None,
            ext: OpaqueExtensions::default(),
        }
    }

    fn device() -> DeviceKeyBundle {
        DeviceKeyBundle::generate(1, &mut Counter(3)).unwrap()
    }

    fn sealed(device: &DeviceKeyBundle, grant: &RestoreRendezvousGrant) -> SealedRendezvousGrant {
        hub_crypto::seal_rendezvous_grant(device, grant, &mut Counter(70)).unwrap()
    }

    fn contains(haystack: &[u8], needle: &[u8]) -> bool {
        haystack
            .windows(needle.len())
            .any(|window| window == needle)
    }

    /// RT-12: a held grant's newest backup anchor survives its stored row and a reopen.
    #[test]
    fn a_held_grant_row_keeps_its_newest_backup_anchor() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let device = device();
        let mut anchored = grant(1, 2, 7);
        anchored.newest_backup = Some(AccountBackupVersion {
            counter: 31,
            author_device_id: DeviceId::from_bytes([6; 32]),
        });
        assert!(
            store
                .keep_restore_rendezvous_grant(&sealed(&device, &anchored))
                .unwrap()
        );
        drop(store);
        let store = Store::open(Some(temp.path())).unwrap();
        let (local, owner) = (
            AccountId::from_bytes([2; 32]),
            AccountId::from_bytes([1; 32]),
        );
        let held = store
            .restore_rendezvous_grant(local, owner)
            .unwrap()
            .unwrap();
        assert_eq!(
            hub_crypto::open_rendezvous_grant(&device, &held).unwrap(),
            anchored
        );
    }

    /// A held grant is kept sealed to this device: the stored row holds neither secret, and only
    /// this device opens it.
    #[test]
    fn held_grants_are_sealed_kept_replaced_and_read_only_for_their_holder() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let device = device();
        let local = AccountId::from_bytes([2; 32]);
        let owner = AccountId::from_bytes([1; 32]);
        assert_eq!(store.restore_rendezvous_grant(local, owner).unwrap(), None);
        assert!(
            store
                .keep_restore_rendezvous_grant(&sealed(&device, &grant(1, 2, 7)))
                .unwrap()
        );
        assert!(
            store
                .keep_restore_rendezvous_grant(&sealed(&device, &grant(1, 2, 8)))
                .unwrap()
        );
        drop(store);
        let store = Store::open(Some(temp.path())).unwrap();
        let held = store
            .restore_rendezvous_grant(local, owner)
            .unwrap()
            .unwrap();
        assert_eq!(
            hub_crypto::open_rendezvous_grant(&device, &held).unwrap(),
            grant(1, 2, 8)
        );
        let read = store.database().begin_read().unwrap();
        let table = read
            .open_table(schema::RESTORE_RENDEZVOUS_GRANTS_HELD)
            .unwrap();
        let row = table.get(owner.as_bytes().as_slice()).unwrap().unwrap();
        assert!(!contains(row.value(), &grant(1, 2, 8).seal_key));
        assert!(!contains(row.value(), &grant(1, 2, 8).holder_secret));
        drop((row, table, read));
        assert_eq!(
            store
                .restore_rendezvous_grant(AccountId::from_bytes([3; 32]), owner)
                .unwrap(),
            None,
            "a grant for another holder is not this account's"
        );
    }

    /// A held grant goes once its owner is no longer an accepted contact, or is blocked.
    #[test]
    fn held_grants_of_former_or_blocked_friends_are_pruned() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let device = device();
        let local = AccountId::from_bytes([2; 32]);
        for owner in [1, 4, 5] {
            store
                .keep_restore_rendezvous_grant(&sealed(&device, &grant(owner, 2, owner)))
                .unwrap();
        }
        let blocked = AccountId::from_bytes([5; 32]);
        {
            let write = store.database().begin_write().unwrap();
            crate::account_blocks::replace_in_write(
                &write,
                local,
                &BTreeMap::from([(blocked, hub_core::ids::OperationId::from_bytes([9; 32]))]),
            )
            .unwrap();
            write.commit().unwrap();
        }
        let accepted = BTreeSet::from([AccountId::from_bytes([1; 32]), blocked]);
        assert_eq!(
            store
                .prune_restore_rendezvous_grants_held(local, &accepted)
                .unwrap(),
            2
        );
        assert_eq!(store.restore_rendezvous_grants_held_count().unwrap(), 1);
        assert!(
            store
                .restore_rendezvous_grant(local, AccountId::from_bytes([1; 32]))
                .unwrap()
                .is_some()
        );
        assert_eq!(
            store
                .prune_restore_rendezvous_grants_held(local, &accepted)
                .unwrap(),
            0
        );
        assert!(
            store
                .forget_restore_rendezvous_grant(AccountId::from_bytes([1; 32]))
                .unwrap()
        );
        assert_eq!(store.restore_rendezvous_grants_held_count().unwrap(), 0);
    }

    #[test]
    fn sent_grants_are_recorded_and_forgotten() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let (first, second) = (
            AccountId::from_bytes([3; 32]),
            AccountId::from_bytes([4; 32]),
        );
        assert!(
            store
                .record_restore_rendezvous_grant_sent(first, 7)
                .unwrap()
        );
        assert!(
            store
                .record_restore_rendezvous_grant_sent(second, 7)
                .unwrap()
        );
        assert!(
            store
                .record_restore_rendezvous_grant_sent(first, 8)
                .unwrap()
        );
        assert_eq!(
            store.restore_rendezvous_grants_sent().unwrap(),
            BTreeMap::from([(first, 8), (second, 7)])
        );
        assert_eq!(
            store
                .forget_restore_rendezvous_grants_sent(&[second, AccountId::from_bytes([9; 32])])
                .unwrap(),
            1
        );
        assert_eq!(
            store.restore_rendezvous_grants_sent().unwrap(),
            BTreeMap::from([(first, 8)])
        );
    }

    #[test]
    fn a_rotation_forgets_every_sent_grant_and_the_parked_packet() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let friend = AccountId::from_bytes([3; 32]);
        assert_eq!(store.restore_seal_generation().unwrap(), 0);
        store
            .record_restore_rendezvous_grant_sent(friend, 7)
            .unwrap();
        assert!(store.keep_restore_parked_packet(0, b"parked").unwrap());
        assert!(
            !store.keep_restore_parked_packet(1, b"later").unwrap(),
            "a packet of another generation is not kept"
        );
        assert_eq!(
            store.restore_parked_packet().unwrap().as_deref(),
            Some(&b"parked"[..])
        );
        assert_eq!(
            store.restore_rendezvous_grants_sent().unwrap(),
            BTreeMap::from([(friend, 7)]),
            "the generation rows are not contacts"
        );

        assert_eq!(store.rotate_restore_seal_generation().unwrap(), 1);
        assert_eq!(store.restore_seal_generation().unwrap(), 1);
        assert!(store.restore_rendezvous_grants_sent().unwrap().is_empty());
        assert_eq!(store.restore_parked_packet().unwrap(), None);

        assert_eq!(store.raise_restore_seal_generation(0).unwrap(), 1);
        assert_eq!(store.raise_restore_seal_generation(5).unwrap(), 5);
        assert_eq!(store.restore_seal_generation().unwrap(), 5);
    }

    /// A grant of an earlier generation, or an older one of the same, never takes the place of a
    /// newer grant this device can open; a held row it cannot open gives way.
    #[test]
    fn a_held_grant_gives_way_only_to_a_newer_one() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let device = device();
        let (local, owner) = (
            AccountId::from_bytes([2; 32]),
            AccountId::from_bytes([1; 32]),
        );
        let of = |generation: u32, expires_at_ms: u64| {
            let mut grant = grant(1, 2, 7);
            grant.generation = generation;
            grant.expires_at_ms = expires_at_ms;
            grant
        };
        let held = |store: &Store| {
            let held = store
                .restore_rendezvous_grant(local, owner)
                .unwrap()
                .unwrap();
            (held.generation, held.expires_at_ms)
        };
        let keep = |store: &Store, grant: &RestoreRendezvousGrant| {
            store
                .keep_restore_rendezvous_grant(&sealed(&device, grant))
                .unwrap()
        };
        assert!(keep(&store, &of(65_536, 100)));
        assert!(!keep(&store, &of(3, 900)));
        assert!(!keep(&store, &of(65_536, 99)));
        assert_eq!(held(&store), (65_536, 100));
        assert!(keep(&store, &of(65_536, 100)));
        assert!(keep(&store, &of(65_536, 101)));
        assert!(keep(&store, &of(65_537, 50)));
        assert_eq!(held(&store), (65_537, 50));

        let replaced = DeviceKeyBundle::generate(2, &mut Counter(90)).unwrap();
        assert!(
            store
                .keep_restore_rendezvous_grant(&sealed(&replaced, &of(0, 10)))
                .unwrap(),
            "a grant sealed to an earlier device key opens nothing"
        );
        assert_eq!(held(&store), (0, 10));
    }

    /// The rows a followed generation leaves: every contact is owed, the parked packet is
    /// dropped, and a revocation stays unparked until a packet of its generation is kept.
    #[test]
    fn a_raise_owes_every_contact_and_a_revocation_waits_for_its_packet() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let (first, second) = (
            AccountId::from_bytes([3; 32]),
            AccountId::from_bytes([4; 32]),
        );
        store
            .record_restore_rendezvous_grant_sent(first, 7)
            .unwrap();
        assert!(store.keep_restore_parked_packet(0, b"parked").unwrap());
        assert_eq!(store.raise_restore_seal_generation(9).unwrap(), 9);
        assert_eq!(
            store.restore_rendezvous_grants_sent().unwrap(),
            BTreeMap::from([(first, 0)])
        );
        assert_eq!(store.restore_parked_packet().unwrap(), None);
        assert!(!store.restore_revocation_unparked().unwrap());

        assert_eq!(
            store.note_restore_grant_holders(&[first, second]).unwrap(),
            1
        );
        store
            .record_restore_rendezvous_grant_sent(second, 8)
            .unwrap();
        assert_eq!(
            store.note_restore_grant_holders(&[first, second]).unwrap(),
            0
        );
        assert_eq!(
            store.restore_rendezvous_grants_sent().unwrap(),
            BTreeMap::from([(first, 0), (second, 8)]),
            "a noted contact keeps what it was sent"
        );

        assert_eq!(store.rotate_restore_seal_generation().unwrap(), 10);
        assert_eq!(store.raise_restore_seal_generation(12).unwrap(), 12);
        assert!(store.restore_revocation_unparked().unwrap());
        assert!(!store.keep_restore_parked_packet(10, b"late").unwrap());
        assert!(store.restore_revocation_unparked().unwrap());
        assert!(store.keep_restore_parked_packet(12, b"now").unwrap());
        assert!(!store.restore_revocation_unparked().unwrap());
    }

    /// The repair of a store an earlier build wrote runs once, across rotations and a reopen,
    /// and counts a revocation that build made as not yet parked.
    #[test]
    fn every_contact_is_owed_once_more_a_single_time() {
        for revoked_before in [false, true] {
            let temp = tempfile::tempdir().unwrap();
            let store = Store::open(Some(temp.path())).unwrap();
            let friend = AccountId::from_bytes([3; 32]);
            store
                .raise_restore_seal_generation(65_536 + u32::from(revoked_before))
                .unwrap();
            store
                .record_restore_rendezvous_grant_sent(friend, 7)
                .unwrap();
            assert!(store.owe_restore_grants_once_more().unwrap());
            assert_eq!(
                store.restore_rendezvous_grants_sent().unwrap(),
                BTreeMap::from([(friend, 0)])
            );
            assert_eq!(store.restore_revocation_unparked().unwrap(), revoked_before);
            store.rotate_restore_seal_generation().unwrap();
            store
                .record_restore_rendezvous_grant_sent(friend, 8)
                .unwrap();
            drop(store);
            let store = Store::open(Some(temp.path())).unwrap();
            assert!(!store.owe_restore_grants_once_more().unwrap());
            assert_eq!(
                store.restore_rendezvous_grants_sent().unwrap(),
                BTreeMap::from([(friend, 8)])
            );
        }
    }

    /// C1: the old wall kept the account on generation 65,535 forever, so later unfriends no
    /// longer revoked anything. A rotation past it moves on to the next epoch, every time.
    #[test]
    fn rotation_keeps_moving_past_the_old_last_generation() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let last_of_first = hub_core::restore_locator::RESTORE_SEAL_GENERATIONS - 1;
        assert_eq!(
            store.raise_restore_seal_generation(last_of_first).unwrap(),
            last_of_first
        );
        for expected in last_of_first + 1..=last_of_first + 3 {
            assert_eq!(store.rotate_restore_seal_generation().unwrap(), expected);
        }
        assert_eq!(
            hub_core::restore_locator::restore_seal_epoch(store.restore_seal_generation().unwrap()),
            1
        );
        assert_eq!(
            store.raise_restore_seal_generation(u32::MAX - 1).unwrap(),
            u32::MAX - 1,
            "a restored device learns a later epoch's generation unclipped"
        );
    }
}
