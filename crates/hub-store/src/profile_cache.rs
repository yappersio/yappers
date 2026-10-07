//! Bounded local cache and normalized prefix index for signed profile cards.

use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    ids::AccountId,
    profile_card::ProfileCard,
    wire::ContactState,
};
use hub_crypto::{CryptographicallyVerifiedProfileCard, verify_profile_card};
use hub_viewbase::ValidatedManifest;
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};
use unicode_normalization::UnicodeNormalization;

use crate::{Store, StoreError, schema};

const VALUE_VERSION: u16 = 1;
const VALUE_HEADER_BYTES: usize = 2 + 8 + 4;
const CACHE_KEY_BYTES: usize = AccountId::BYTE_LEN * 2;
const INDEX_SEPARATOR: u8 = 0xff;
const INDEX_MARKER: &[u8] = &[1];
const MAX_NORMALIZED_QUERY_BYTES: usize = 512;

pub const MAX_PROFILE_CACHE_ENTRIES_PER_ACCOUNT: usize = 513;
pub const MAX_PROFILE_CACHE_ENTRIES_TOTAL: usize = 4_096;
pub const MAX_PROFILE_SEARCH_RESULTS: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileCachePutOutcome {
    Inserted,
    Updated,
    AlreadyPresent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileCacheSnapshot {
    card: ProfileCard,
    cached_at_ms: u64,
}

impl ProfileCacheSnapshot {
    #[must_use]
    pub fn card(&self) -> &ProfileCard {
        &self.card
    }

    #[must_use]
    pub const fn cached_at_ms(&self) -> u64 {
        self.cached_at_ms
    }
}

pub struct ProfileCacheRepository<'store> {
    store: &'store Store,
}

impl<'store> ProfileCacheRepository<'store> {
    #[must_use]
    pub const fn new(store: &'store Store) -> Self {
        Self { store }
    }

    pub fn put(
        &self,
        local_account: AccountId,
        manifest: &ValidatedManifest,
        verified: &CryptographicallyVerifiedProfileCard,
        cached_at_ms: u64,
    ) -> Result<ProfileCachePutOutcome, ProfileCacheStoreError> {
        if cached_at_ms == 0 || manifest.manifest() != verified.resolved_manifest() {
            return Err(ProfileCacheStoreError::InvalidProfile);
        }
        let card = verified.card();
        let profile_account = card.unsigned.account_id;
        if !visible_accounts(self.store, local_account)?.contains(&profile_account) {
            return Err(ProfileCacheStoreError::ProfileNotVisible);
        }
        let key = cache_key(local_account, profile_account);
        let encoded = encode_value(card, cached_at_ms)?;
        let normalized = normalize(card.unsigned.display_name.as_str());
        let new_index_key = index_key(local_account, profile_account, &normalized)?;
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let prepared_manifest = crate::manifest::prepare_trusted_in_read(&read, manifest)?;
        drop(read);

        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        write
            .set_durability(redb::Durability::Immediate)
            .map_err(StoreError::from)?;
        write.set_two_phase_commit(true);
        write.set_quick_repair(true);
        require_visible_contact(&write, local_account, profile_account)?;
        crate::manifest::apply_prepared_trusted_in_write(&write, &prepared_manifest)?;

        let existing = {
            let table = write
                .open_table(schema::PROFILE_CACHE)
                .map_err(StoreError::from)?;
            audit_cache_table(&table)?;
            table
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .map(|value| decode_value(value.value(), local_account, profile_account))
                .transpose()?
        };
        let outcome = classify_update(existing.as_ref(), card)?;
        if outcome == ProfileCachePutOutcome::AlreadyPresent {
            write.commit().map_err(StoreError::from)?;
            return Ok(outcome);
        }
        enforce_quota(&write, local_account, existing.is_some())?;

        if let Some(existing) = &existing {
            let old_normalized = normalize(existing.card.unsigned.display_name.as_str());
            let old_index_key = index_key(local_account, profile_account, &old_normalized)?;
            write
                .open_table(schema::PROFILE_SEARCH_INDEX)
                .map_err(StoreError::from)?
                .remove(old_index_key.as_slice())
                .map_err(StoreError::from)?;
        }
        write
            .open_table(schema::PROFILE_CACHE)
            .map_err(StoreError::from)?
            .insert(key.as_slice(), encoded.as_slice())
            .map_err(StoreError::from)?;
        write
            .open_table(schema::PROFILE_SEARCH_INDEX)
            .map_err(StoreError::from)?
            .insert(new_index_key.as_slice(), INDEX_MARKER)
            .map_err(StoreError::from)?;
        write.commit().map_err(StoreError::from)?;
        Ok(outcome)
    }

    pub fn get(
        &self,
        local_account: AccountId,
        profile_account: AccountId,
    ) -> Result<Option<ProfileCacheSnapshot>, ProfileCacheStoreError> {
        if !visible_accounts(self.store, local_account)?.contains(&profile_account) {
            return Ok(None);
        }
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let table = read
            .open_table(schema::PROFILE_CACHE)
            .map_err(StoreError::from)?;
        table
            .get(cache_key(local_account, profile_account).as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_value(value.value(), local_account, profile_account))
            .transpose()
    }

    pub fn search(
        &self,
        local_account: AccountId,
        query: &str,
        limit: usize,
    ) -> Result<Vec<ProfileCacheSnapshot>, ProfileCacheStoreError> {
        if limit > MAX_PROFILE_SEARCH_RESULTS {
            return Err(ProfileCacheStoreError::InvalidSearch);
        }
        if limit == 0 {
            return Ok(Vec::new());
        }
        let normalized_query = normalize(query);
        if normalized_query.len() > MAX_NORMALIZED_QUERY_BYTES {
            return Err(ProfileCacheStoreError::InvalidSearch);
        }
        let allowed = visible_accounts(self.store, local_account)?;
        let mut prefix = Vec::with_capacity(AccountId::BYTE_LEN + normalized_query.len());
        prefix.extend_from_slice(local_account.as_bytes());
        prefix.extend_from_slice(normalized_query.as_bytes());

        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let index = read
            .open_table(schema::PROFILE_SEARCH_INDEX)
            .map_err(StoreError::from)?;
        let cache = read
            .open_table(schema::PROFILE_CACHE)
            .map_err(StoreError::from)?;
        let mut results = Vec::new();
        for entry in index.iter().map_err(StoreError::from)? {
            let (index_key, marker) = entry.map_err(StoreError::from)?;
            if marker.value() != INDEX_MARKER || !index_key.value().starts_with(&prefix) {
                continue;
            }
            let (_, profile_account, _) = decode_index_key(index_key.value())?;
            if !allowed.contains(&profile_account) {
                continue;
            }
            let value = cache
                .get(cache_key(local_account, profile_account).as_slice())
                .map_err(StoreError::from)?
                .ok_or(ProfileCacheStoreError::Corrupt(
                    "profile index target is missing",
                ))?;
            results.push(decode_value(value.value(), local_account, profile_account)?);
            if results.len() == limit {
                break;
            }
        }
        Ok(results)
    }
}

pub(crate) fn audit(store: &Store) -> Result<(), StoreError> {
    let read = store.database().begin_read().map_err(StoreError::from)?;
    let cache = read
        .open_table(schema::PROFILE_CACHE)
        .map_err(StoreError::from)?;
    let index = read
        .open_table(schema::PROFILE_SEARCH_INDEX)
        .map_err(StoreError::from)?;
    let entries =
        audit_cache_table(&cache).map_err(|_| StoreError::Corrupt("profile cache audit failed"))?;
    if index.len().map_err(StoreError::from)? != cache.len().map_err(StoreError::from)? {
        return Err(StoreError::Corrupt("profile search index count mismatch"));
    }
    for (local_account, profile_account, snapshot) in entries {
        let manifest = store
            .manifests()
            .get_trusted(profile_account, snapshot.card.unsigned.manifest_id)
            .map_err(|_| StoreError::Corrupt("profile manifest audit failed"))?
            .ok_or(StoreError::Corrupt("profile manifest is missing"))?;
        verify_profile_card(&snapshot.card, &manifest)
            .map_err(|_| StoreError::Corrupt("profile signature audit failed"))?;
        let normalized = normalize(snapshot.card.unsigned.display_name.as_str());
        let expected = index_key(local_account, profile_account, &normalized)
            .map_err(|_| StoreError::Corrupt("profile index key is invalid"))?;
        let marker = index
            .get(expected.as_slice())
            .map_err(StoreError::from)?
            .ok_or(StoreError::Corrupt("profile search index is missing"))?;
        if marker.value() != INDEX_MARKER {
            return Err(StoreError::Corrupt(
                "profile search index marker is invalid",
            ));
        }
    }
    for entry in index.iter().map_err(StoreError::from)? {
        let (key, marker) = entry.map_err(StoreError::from)?;
        if marker.value() != INDEX_MARKER {
            return Err(StoreError::Corrupt(
                "profile search index marker is invalid",
            ));
        }
        let (local_account, profile_account, normalized) = decode_index_key(key.value())
            .map_err(|_| StoreError::Corrupt("profile search index key is invalid"))?;
        let value = cache
            .get(cache_key(local_account, profile_account).as_slice())
            .map_err(StoreError::from)?
            .ok_or(StoreError::Corrupt(
                "profile search index target is missing",
            ))?;
        let snapshot = decode_value(value.value(), local_account, profile_account)
            .map_err(|_| StoreError::Corrupt("profile cache value is invalid"))?;
        if normalize(snapshot.card.unsigned.display_name.as_str()) != normalized {
            return Err(StoreError::Corrupt("profile search index value mismatch"));
        }
    }
    Ok(())
}

/// The repair after a failed [`audit`]: empties the cache and its index, but keeps each account's
/// own card when it still decodes and verifies against its trusted manifest, so the account's
/// own profile survives. Other people's cards are fetched again: the publication rows go too,
/// so this device sends its card to every contact once more, and a contact that repaired its own
/// cache -- as every device does when a card's layout changed (P-FORWARD-COMPAT) -- sends its
/// card back.
pub(crate) fn reset_keeping_own(store: &Store) -> Result<(), StoreError> {
    let mut own = Vec::new();
    {
        let read = store.database().begin_read()?;
        let cache = read.open_table(schema::PROFILE_CACHE)?;
        for row in cache.iter()? {
            let (key, value) = row?;
            let Ok((local_account, profile_account)) = decode_cache_key(key.value()) else {
                continue;
            };
            if local_account != profile_account {
                continue;
            }
            let Ok(snapshot) = decode_value(value.value(), local_account, profile_account) else {
                continue;
            };
            let verified = store
                .manifests()
                .get_trusted(profile_account, snapshot.card.unsigned.manifest_id)
                .ok()
                .flatten()
                .is_some_and(|manifest| verify_profile_card(&snapshot.card, &manifest).is_ok());
            let normalized = normalize(snapshot.card.unsigned.display_name.as_str());
            if let (true, Ok(index)) = (
                verified,
                index_key(local_account, profile_account, &normalized),
            ) {
                own.push((key.value().to_vec(), value.value().to_vec(), index));
            }
        }
    }
    let write = store.database().begin_write()?;
    write.delete_table(schema::PROFILE_CACHE)?;
    write.delete_table(schema::PROFILE_SEARCH_INDEX)?;
    write.delete_table(schema::PROFILE_CARD_PUBLICATIONS)?;
    write.open_table(schema::PROFILE_CARD_PUBLICATIONS)?;
    {
        let mut cache = write.open_table(schema::PROFILE_CACHE)?;
        let mut index = write.open_table(schema::PROFILE_SEARCH_INDEX)?;
        for (key, value, index_key) in own {
            cache.insert(key.as_slice(), value.as_slice())?;
            index.insert(index_key.as_slice(), INDEX_MARKER)?;
        }
    }
    write.commit()?;
    Ok(())
}

fn require_visible_contact(
    write: &redb::WriteTransaction,
    local_account: AccountId,
    profile_account: AccountId,
) -> Result<(), ProfileCacheStoreError> {
    if local_account == profile_account {
        return Ok(());
    }
    let table = write
        .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)
        .map_err(StoreError::from)?;
    let checkpoint = table
        .get(local_account.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .ok_or(ProfileCacheStoreError::ProfileNotVisible)?;
    let checkpoint =
        decode_canonical_body::<hub_core::account_view::AccountViewCheckpoint>(checkpoint.value())
            .map_err(|_| ProfileCacheStoreError::Corrupt("account view checkpoint is invalid"))?;
    checkpoint
        .validate_integrity()
        .map_err(|_| ProfileCacheStoreError::Corrupt("account view checkpoint is invalid"))?;
    if checkpoint.account_id != local_account
        || !checkpoint
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .any(|contact| {
                contact.peer_account == profile_account && contact.state == ContactState::ACCEPTED
            })
    {
        return Err(ProfileCacheStoreError::ProfileNotVisible);
    }
    Ok(())
}

fn visible_accounts(
    store: &Store,
    local_account: AccountId,
) -> Result<BTreeSet<AccountId>, ProfileCacheStoreError> {
    let mut allowed = BTreeSet::from([local_account]);
    if let Some(checkpoint) = store
        .account_views()
        .load_current_checkpoint(local_account)?
    {
        allowed.extend(
            checkpoint
                .snapshot
                .id_body
                .contacts
                .as_slice()
                .iter()
                .filter(|contact| contact.state == ContactState::ACCEPTED)
                .map(|contact| contact.peer_account),
        );
    }
    Ok(allowed)
}

fn classify_update(
    existing: Option<&ProfileCacheSnapshot>,
    proposed: &ProfileCard,
) -> Result<ProfileCachePutOutcome, ProfileCacheStoreError> {
    let Some(existing) = existing else {
        return Ok(ProfileCachePutOutcome::Inserted);
    };
    let current = &existing.card;
    if proposed.unsigned.manifest_generation < current.unsigned.manifest_generation
        || (proposed.unsigned.manifest_generation == current.unsigned.manifest_generation
            && proposed.unsigned.manifest_id != current.unsigned.manifest_id)
    {
        return Err(ProfileCacheStoreError::StaleProfile);
    }
    if proposed.unsigned.profile_revision < current.unsigned.profile_revision {
        return Err(ProfileCacheStoreError::StaleProfile);
    }
    if proposed.unsigned.profile_revision == current.unsigned.profile_revision {
        if !same_profile(proposed, current) {
            return Err(ProfileCacheStoreError::ConflictingProfile);
        }
        if proposed.unsigned.manifest_generation == current.unsigned.manifest_generation {
            return Ok(ProfileCachePutOutcome::AlreadyPresent);
        }
    }
    Ok(ProfileCachePutOutcome::Updated)
}

/// Whether two cards of one revision show the same profile.
fn same_profile(left: &ProfileCard, right: &ProfileCard) -> bool {
    let (left, right) = (&left.unsigned, &right.unsigned);
    left.display_name == right.display_name
        && left.about == right.about
        && left.status == right.status
        && left.small_avatar == right.small_avatar
        && left.ext.banner == right.ext.banner
}

fn enforce_quota(
    write: &redb::WriteTransaction,
    local_account: AccountId,
    replacing: bool,
) -> Result<(), ProfileCacheStoreError> {
    if replacing {
        return Ok(());
    }
    let table = write
        .open_table(schema::PROFILE_CACHE)
        .map_err(StoreError::from)?;
    if usize::try_from(table.len().map_err(StoreError::from)?)
        .map_err(|_| ProfileCacheStoreError::QuotaExceeded)?
        >= MAX_PROFILE_CACHE_ENTRIES_TOTAL
    {
        return Err(ProfileCacheStoreError::QuotaExceeded);
    }
    let mut count = 0_usize;
    for entry in table.iter().map_err(StoreError::from)? {
        let (key, _) = entry.map_err(StoreError::from)?;
        if key.value().starts_with(local_account.as_bytes()) {
            count = count
                .checked_add(1)
                .ok_or(ProfileCacheStoreError::QuotaExceeded)?;
        }
    }
    if count >= MAX_PROFILE_CACHE_ENTRIES_PER_ACCOUNT {
        return Err(ProfileCacheStoreError::QuotaExceeded);
    }
    Ok(())
}

fn audit_cache_table<T>(
    table: &T,
) -> Result<Vec<(AccountId, AccountId, ProfileCacheSnapshot)>, ProfileCacheStoreError>
where
    T: ReadableTable<&'static [u8], &'static [u8]>,
{
    let mut per_account = BTreeMap::<AccountId, usize>::new();
    let mut entries = Vec::new();
    for entry in table.iter().map_err(StoreError::from)? {
        let (key, value) = entry.map_err(StoreError::from)?;
        let (local_account, profile_account) = decode_cache_key(key.value())?;
        let snapshot = decode_value(value.value(), local_account, profile_account)?;
        let count = per_account.entry(local_account).or_default();
        *count = count
            .checked_add(1)
            .ok_or(ProfileCacheStoreError::QuotaExceeded)?;
        if *count > MAX_PROFILE_CACHE_ENTRIES_PER_ACCOUNT
            || entries.len() >= MAX_PROFILE_CACHE_ENTRIES_TOTAL
        {
            return Err(ProfileCacheStoreError::QuotaExceeded);
        }
        entries.push((local_account, profile_account, snapshot));
    }
    Ok(entries)
}

fn normalize(value: &str) -> String {
    value
        .nfkc()
        .flat_map(char::to_lowercase)
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn cache_key(local_account: AccountId, profile_account: AccountId) -> [u8; CACHE_KEY_BYTES] {
    let mut key = [0; CACHE_KEY_BYTES];
    key[..AccountId::BYTE_LEN].copy_from_slice(local_account.as_bytes());
    key[AccountId::BYTE_LEN..].copy_from_slice(profile_account.as_bytes());
    key
}

fn decode_cache_key(key: &[u8]) -> Result<(AccountId, AccountId), ProfileCacheStoreError> {
    if key.len() != CACHE_KEY_BYTES {
        return Err(ProfileCacheStoreError::Corrupt(
            "profile cache key is invalid",
        ));
    }
    Ok((
        AccountId::from_bytes(key[..AccountId::BYTE_LEN].try_into().unwrap()),
        AccountId::from_bytes(key[AccountId::BYTE_LEN..].try_into().unwrap()),
    ))
}

fn index_key(
    local_account: AccountId,
    profile_account: AccountId,
    normalized: &str,
) -> Result<Vec<u8>, ProfileCacheStoreError> {
    if normalized.len() > MAX_NORMALIZED_QUERY_BYTES {
        return Err(ProfileCacheStoreError::InvalidProfile);
    }
    let mut key = Vec::with_capacity(CACHE_KEY_BYTES + 1 + normalized.len());
    key.extend_from_slice(local_account.as_bytes());
    key.extend_from_slice(normalized.as_bytes());
    key.push(INDEX_SEPARATOR);
    key.extend_from_slice(profile_account.as_bytes());
    Ok(key)
}

fn decode_index_key(key: &[u8]) -> Result<(AccountId, AccountId, String), ProfileCacheStoreError> {
    if !(CACHE_KEY_BYTES + 1..=CACHE_KEY_BYTES + 1 + MAX_NORMALIZED_QUERY_BYTES)
        .contains(&key.len())
    {
        return Err(ProfileCacheStoreError::Corrupt(
            "profile index key is invalid",
        ));
    }
    let profile_offset = key.len() - AccountId::BYTE_LEN;
    let separator = profile_offset - 1;
    if key[separator] != INDEX_SEPARATOR {
        return Err(ProfileCacheStoreError::Corrupt(
            "profile index key is invalid",
        ));
    }
    let normalized = std::str::from_utf8(&key[AccountId::BYTE_LEN..separator])
        .map_err(|_| ProfileCacheStoreError::Corrupt("profile index key is invalid"))?
        .to_owned();
    Ok((
        AccountId::from_bytes(key[..AccountId::BYTE_LEN].try_into().unwrap()),
        AccountId::from_bytes(key[profile_offset..].try_into().unwrap()),
        normalized,
    ))
}

fn encode_value(card: &ProfileCard, cached_at_ms: u64) -> Result<Vec<u8>, ProfileCacheStoreError> {
    let canonical = encode_canonical_body(card)?;
    let length =
        u32::try_from(canonical.len()).map_err(|_| ProfileCacheStoreError::InvalidProfile)?;
    let mut encoded = Vec::with_capacity(VALUE_HEADER_BYTES + canonical.len());
    encoded.extend_from_slice(&VALUE_VERSION.to_be_bytes());
    encoded.extend_from_slice(&cached_at_ms.to_be_bytes());
    encoded.extend_from_slice(&length.to_be_bytes());
    encoded.extend_from_slice(&canonical);
    Ok(encoded)
}

fn decode_value(
    encoded: &[u8],
    _local_account: AccountId,
    profile_account: AccountId,
) -> Result<ProfileCacheSnapshot, ProfileCacheStoreError> {
    if encoded.len() < VALUE_HEADER_BYTES {
        return Err(ProfileCacheStoreError::Corrupt(
            "profile cache value is truncated",
        ));
    }
    if u16::from_be_bytes(encoded[..2].try_into().unwrap()) != VALUE_VERSION {
        return Err(ProfileCacheStoreError::Corrupt(
            "profile cache version is unsupported",
        ));
    }
    let cached_at_ms = u64::from_be_bytes(encoded[2..10].try_into().unwrap());
    let declared = usize::try_from(u32::from_be_bytes(encoded[10..14].try_into().unwrap()))
        .map_err(|_| ProfileCacheStoreError::Corrupt("profile cache length is invalid"))?;
    if cached_at_ms == 0 || declared != encoded.len() - VALUE_HEADER_BYTES {
        return Err(ProfileCacheStoreError::Corrupt(
            "profile cache value is invalid",
        ));
    }
    let card = decode_canonical_body::<ProfileCard>(&encoded[VALUE_HEADER_BYTES..])
        .map_err(|_| ProfileCacheStoreError::Corrupt("profile card is invalid"))?;
    if card.unsigned.account_id != profile_account {
        return Err(ProfileCacheStoreError::Corrupt(
            "profile cache selector mismatch",
        ));
    }
    Ok(ProfileCacheSnapshot { card, cached_at_ms })
}

#[derive(Debug, thiserror::Error)]
pub enum ProfileCacheStoreError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    #[error(transparent)]
    Manifest(#[from] crate::ManifestStoreError),
    #[error(transparent)]
    AccountView(#[from] crate::AccountViewCheckpointStoreError),
    #[error("profile card or manifest evidence is invalid")]
    InvalidProfile,
    #[error("profile is not visible to this local account")]
    ProfileNotVisible,
    #[error("profile revision is stale")]
    StaleProfile,
    #[error("profile revision conflicts with cached data")]
    ConflictingProfile,
    #[error("profile cache quota is exceeded")]
    QuotaExceeded,
    #[error("profile search request is invalid")]
    InvalidSearch,
    #[error("profile cache is corrupt: {0}")]
    Corrupt(&'static str),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shorter_name_cannot_alias_longer_prefix_through_peer_bytes() {
        let local = AccountId::from_bytes([1; 32]);
        let peer = AccountId::from_bytes([b'd'; 32]);
        let key = index_key(local, peer, "a").unwrap();
        let mut longer_prefix = local.as_bytes().to_vec();
        longer_prefix.extend_from_slice(b"ad");

        assert!(!key.starts_with(&longer_prefix));
        assert_eq!(decode_index_key(&key).unwrap(), (local, peer, "a".into()));
    }
}
