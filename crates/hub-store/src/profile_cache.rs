//! Bounded local cache and normalized prefix index for signed profile cards.

use std::collections::{BTreeMap, BTreeSet};

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    ids::AccountId,
    profile_card::ProfileCard,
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
/// bound: object -- the size of one item; nothing accumulates.
const MAX_NORMALIZED_QUERY_BYTES: usize = 512;

/// All supported live relationships and the owner, with room for convergent overshoot.
///
/// bound: live -- follows the live relationships; freed when a contact is removed.
pub const MAX_PROFILE_CACHE_ENTRIES_PER_ACCOUNT: usize =
    hub_core::limits::MAX_VISIBLE_PROFILE_ACCOUNTS;
/// bound: live -- a cache; entries of contacts no longer visible are evicted.
pub const MAX_PROFILE_CACHE_ENTRIES_TOTAL: usize = 65_536;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_PROFILE_SEARCH_RESULTS: usize = 50;

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static VISIBILITY_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Visibility checkpoint reads on this thread, resetting the cost-test counter.
#[cfg(any(test, feature = "test-support"))]
pub fn take_profile_cache_visibility_reads_for_test() -> usize {
    VISIBILITY_READS.with(|reads| reads.replace(0))
}

/// Inspect physical reclamation independently of visibility filtering in integration tests.
#[cfg(any(test, feature = "test-support"))]
pub fn profile_cache_retains_for_test(
    store: &Store,
    local: AccountId,
    peer: AccountId,
) -> Result<bool, ProfileCacheStoreError> {
    let read = store.database().begin_read()?;
    Ok(read
        .open_table(schema::PROFILE_CACHE)?
        .get(cache_key(local, peer).as_slice())?
        .is_some())
}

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
        let key = cache_key(local_account, profile_account);
        let encoded = encode_value(card, cached_at_ms)?;
        let normalized = normalize(card.unsigned.display_name.as_str());
        let new_index_key = index_key(local_account, profile_account, &normalized)?;
        let read = self.store.database().begin_read()?;
        let prepared_manifest = crate::manifest::prepare_trusted_in_read(&read, manifest)?;
        drop(read);

        let write = crate::durable_write(&self.store.database())?;
        require_visible_contact(&write, local_account, profile_account)?;
        crate::manifest::apply_prepared_trusted_in_write(&write, &prepared_manifest)?;

        let existing = {
            let table = write.open_table(schema::PROFILE_CACHE)?;
            // Full signature/index auditing belongs to the deferred audit, not every insert.
            table
                .get(key.as_slice())?
                .map(|value| decode_value(value.value(), local_account, profile_account))
                .transpose()?
        };
        let outcome = classify_update(existing.as_ref(), card)?;
        if outcome == ProfileCachePutOutcome::AlreadyPresent {
            write.commit()?;
            return Ok(outcome);
        }
        enforce_quota(&write, local_account, existing.is_some())?;

        if let Some(existing) = &existing {
            let old_normalized = normalize(existing.card.unsigned.display_name.as_str());
            let old_index_key = index_key(local_account, profile_account, &old_normalized)?;
            write
                .open_table(schema::PROFILE_SEARCH_INDEX)?
                .remove(old_index_key.as_slice())?;
        }
        write
            .open_table(schema::PROFILE_CACHE)?
            .insert(key.as_slice(), encoded.as_slice())?;
        write
            .open_table(schema::PROFILE_SEARCH_INDEX)?
            .insert(new_index_key.as_slice(), INDEX_MARKER)?;
        write.commit()?;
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
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::PROFILE_CACHE)?;
        table
            .get(cache_key(local_account, profile_account).as_slice())?
            .map(|value| decode_value(value.value(), local_account, profile_account))
            .transpose()
    }

    /// Current visibility from the publication's accepted-contact index. Its own-evidence and
    /// pair invalidation fences are the same ones used by accepted packet admission (MEDIUM-4).
    pub fn is_visible(
        &self,
        local_account: AccountId,
        profile_account: AccountId,
    ) -> Result<bool, ProfileCacheStoreError> {
        if local_account == profile_account {
            return Ok(true);
        }
        let read = self.store.database().begin_read()?;
        if crate::account_evidence::accepted_since_published_in_read(
            &read,
            local_account,
            profile_account,
        )? {
            return Ok(true);
        }
        drop(read);
        Ok(visible_accounts(self.store, local_account)?.contains(&profile_account))
    }

    /// [`Self::get`] for many accounts at once: one visibility read of the account checkpoint and
    /// one read transaction for them all, so a projection of N contacts stays linear (G7-02).
    /// Accounts `local_account` may not see, and accounts with no cached card, are left out.
    pub fn get_many(
        &self,
        local_account: AccountId,
        profile_accounts: impl IntoIterator<Item = AccountId>,
    ) -> Result<BTreeMap<AccountId, ProfileCacheSnapshot>, ProfileCacheStoreError> {
        let visible = visible_accounts(self.store, local_account)?;
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::PROFILE_CACHE)?;
        let mut profiles = BTreeMap::new();
        for profile_account in profile_accounts {
            if !visible.contains(&profile_account) {
                continue;
            }
            if let Some(value) = table.get(cache_key(local_account, profile_account).as_slice())? {
                profiles.insert(
                    profile_account,
                    decode_value(value.value(), local_account, profile_account)?,
                );
            }
        }
        Ok(profiles)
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

        let read = self.store.database().begin_read()?;
        let index = read.open_table(schema::PROFILE_SEARCH_INDEX)?;
        let cache = read.open_table(schema::PROFILE_CACHE)?;
        let mut results = Vec::new();
        for entry in index.iter()? {
            let (index_key, marker) = entry?;
            if marker.value() != INDEX_MARKER || !index_key.value().starts_with(&prefix) {
                continue;
            }
            let (_, profile_account, _) = decode_index_key(index_key.value())?;
            if !allowed.contains(&profile_account) {
                continue;
            }
            let value = cache
                .get(cache_key(local_account, profile_account).as_slice())?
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
    let read = store.database().begin_read()?;
    let cache = read.open_table(schema::PROFILE_CACHE)?;
    let index = read.open_table(schema::PROFILE_SEARCH_INDEX)?;
    let entries =
        audit_cache_table(&cache).map_err(|_| StoreError::Corrupt("profile cache audit failed"))?;
    if index.len()? != cache.len()? {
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
            .get(expected.as_slice())?
            .ok_or(StoreError::Corrupt("profile search index is missing"))?;
        if marker.value() != INDEX_MARKER {
            return Err(StoreError::Corrupt(
                "profile search index marker is invalid",
            ));
        }
    }
    for entry in index.iter()? {
        let (key, marker) = entry?;
        if marker.value() != INDEX_MARKER {
            return Err(StoreError::Corrupt(
                "profile search index marker is invalid",
            ));
        }
        let (local_account, profile_account, normalized) = decode_index_key(key.value())
            .map_err(|_| StoreError::Corrupt("profile search index key is invalid"))?;
        let value = cache
            .get(cache_key(local_account, profile_account).as_slice())?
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
    match crate::account_evidence::accepted_status_in_write(write, local_account, profile_account)?
    {
        Some(true) => Ok(()),
        Some(false) | None => Err(ProfileCacheStoreError::ProfileNotVisible),
    }
}

fn visible_accounts(
    store: &Store,
    local_account: AccountId,
) -> Result<BTreeSet<AccountId>, ProfileCacheStoreError> {
    #[cfg(any(test, feature = "test-support"))]
    VISIBILITY_READS.with(|reads| reads.set(reads.get() + 1));
    let mut allowed = BTreeSet::from([local_account]);
    if let Some(view) = store.account_views().current_view(local_account)? {
        allowed.extend(view.accepted_contacts());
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
    if proposed.unsigned.manifest_generation > current.unsigned.manifest_generation {
        return Ok(ProfileCachePutOutcome::Updated);
    }
    if proposed.unsigned.profile_revision < current.unsigned.profile_revision {
        return Err(ProfileCacheStoreError::StaleProfile);
    }
    if proposed.unsigned.profile_revision == current.unsigned.profile_revision {
        if !same_profile(proposed, current) {
            return Err(ProfileCacheStoreError::ConflictingProfile);
        }
        return Ok(ProfileCachePutOutcome::AlreadyPresent);
    }
    Ok(ProfileCachePutOutcome::Updated)
}

/// Whether two cards of one revision show the same profile.
fn same_profile(left: &ProfileCard, right: &ProfileCard) -> bool {
    let (left, right) = (&left.unsigned, &right.unsigned);
    left.display_name == right.display_name
        && left.about == right.about
        && left.status == right.status
        && left.ext.banner == right.ext.banner
        && left.ext.automated == right.ext.automated
        && left.ext.ai_operated == right.ext.ai_operated
}

fn enforce_quota(
    write: &redb::WriteTransaction,
    local_account: AccountId,
    replacing: bool,
) -> Result<(), ProfileCacheStoreError> {
    if replacing {
        return Ok(());
    }
    let table = write.open_table(schema::PROFILE_CACHE)?;
    if usize::try_from(table.len()?).map_err(|_| ProfileCacheStoreError::QuotaExceeded)?
        >= MAX_PROFILE_CACHE_ENTRIES_TOTAL
    {
        return Err(ProfileCacheStoreError::QuotaExceeded);
    }
    let mut count = 0_usize;
    let start = cache_key(local_account, AccountId::from_bytes([0; 32]));
    let end = cache_key(local_account, AccountId::from_bytes([u8::MAX; 32]));
    for entry in table.range(start.as_slice()..=end.as_slice())? {
        entry?;
        count += 1;
        if count >= MAX_PROFILE_CACHE_ENTRIES_PER_ACCOUNT {
            break;
        }
    }
    if count >= MAX_PROFILE_CACHE_ENTRIES_PER_ACCOUNT {
        return Err(ProfileCacheStoreError::QuotaExceeded);
    }
    Ok(())
}

/// Reclaim a former contact's card and search row in the checkpoint publication transaction.
/// A temporarily stale/missing checkpoint never evicts visible cards.
pub(crate) fn reclaim_in_write(
    write: &redb::WriteTransaction,
    local: AccountId,
    accepted: &BTreeSet<AccountId>,
) -> Result<(), StoreError> {
    let start = cache_key(local, AccountId::from_bytes([0; 32]));
    let end = cache_key(local, AccountId::from_bytes([u8::MAX; 32]));
    let mut cache = write.open_table(schema::PROFILE_CACHE)?;
    let mut index = write.open_table(schema::PROFILE_SEARCH_INDEX)?;
    let obsolete = cache
        .range(start.as_slice()..=end.as_slice())?
        .map(|row| {
            let (key, value) = row?;
            let (_, peer) = decode_cache_key(key.value())
                .map_err(|_| StoreError::Corrupt("profile cache key"))?;
            if peer == local || accepted.contains(&peer) {
                return Ok(None);
            }
            let snapshot = decode_value(value.value(), local, peer)
                .map_err(|_| StoreError::Corrupt("profile cache value"))?;
            let search = index_key(
                local,
                peer,
                &normalize(snapshot.card.unsigned.display_name.as_str()),
            )
            .map_err(|_| StoreError::Corrupt("profile search key"))?;
            Ok(Some((key.value().to_vec(), search)))
        })
        .collect::<Result<Vec<_>, StoreError>>()?;
    for (key, search) in obsolete.into_iter().flatten() {
        cache.remove(key.as_slice())?;
        index.remove(search.as_slice())?;
    }
    Ok(())
}

/// Reclaims one former contact's card and search row in a peer-row publication transaction.
/// A temporarily stale/missing row never evicts a visible card: the caller only calls this when
/// the published row is no longer Accepted.
pub(crate) fn reclaim_peer_in_write(
    write: &redb::WriteTransaction,
    local: AccountId,
    peer: AccountId,
) -> Result<(), StoreError> {
    if peer == local {
        return Ok(());
    }
    let key = cache_key(local, peer);
    let value = write
        .open_table(schema::PROFILE_CACHE)?
        .get(key.as_slice())?
        .map(|value| value.value().to_vec());
    let Some(value) = value else {
        return Ok(());
    };
    let snapshot = decode_value(&value, local, peer)
        .map_err(|_| StoreError::Corrupt("profile cache value"))?;
    let search = index_key(
        local,
        peer,
        &normalize(snapshot.card.unsigned.display_name.as_str()),
    )
    .map_err(|_| StoreError::Corrupt("profile search key"))?;
    write
        .open_table(schema::PROFILE_CACHE)?
        .remove(key.as_slice())?;
    write
        .open_table(schema::PROFILE_SEARCH_INDEX)?
        .remove(search.as_slice())?;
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
    for entry in table.iter()? {
        let (key, value) = entry?;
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

store_error_from_redb!(ProfileCacheStoreError);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_thousand_visible_profiles_fit_insertion_and_audit_and_removed_rows_are_reclaimed() {
        use hub_core::{
            domain::ProfileDisplayName,
            ids::{DeviceId, ManifestId},
            profile_card::ProfileCardUnsigned,
            wire::{Ed25519PublicKey, Ed25519Signature, WireVersion},
        };
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let local = AccountId::from_bytes([255; 32]);
        let peers: BTreeSet<_> = (1..=3_000_u32)
            .map(|n| {
                let mut bytes = [0; 32];
                bytes[..4].copy_from_slice(&n.to_be_bytes());
                AccountId::from_bytes(bytes)
            })
            .collect();
        let write = store.database().begin_write().unwrap();
        // Shape-valid durable fixtures isolate cache quotas/index maintenance; the integration
        // profile_cache target separately covers signed put, visibility, conflicts and restart.
        for peer in peers.iter().copied().chain([local]) {
            enforce_quota(&write, local, false).unwrap();
            let card = ProfileCard {
                version: WireVersion::new(),
                device_signature: Ed25519Signature::from_bytes([7; 64]),
                unsigned: ProfileCardUnsigned {
                    version: WireVersion::new(),
                    account_id: peer,
                    manifest_id: ManifestId::from_bytes([2; 32]),
                    manifest_generation: 1,
                    signer_device_id: DeviceId::from_bytes([3; 32]),
                    signer_device_generation: 1,
                    signer_public_key: Ed25519PublicKey::from_bytes([4; 32]),
                    profile_revision: 1,
                    display_name: ProfileDisplayName::new("Friend".into()).unwrap(),
                    about: None,
                    status: None,
                    issued_at_ms: 1,
                    ext: Default::default(),
                },
            };
            write
                .open_table(schema::PROFILE_CACHE)
                .unwrap()
                .insert(
                    cache_key(local, peer).as_slice(),
                    encode_value(&card, 1).unwrap().as_slice(),
                )
                .unwrap();
            write
                .open_table(schema::PROFILE_SEARCH_INDEX)
                .unwrap()
                .insert(
                    index_key(local, peer, "friend").unwrap().as_slice(),
                    INDEX_MARKER,
                )
                .unwrap();
        }
        assert_eq!(
            audit_cache_table(&write.open_table(schema::PROFILE_CACHE).unwrap())
                .unwrap()
                .len(),
            3_001
        );
        let removed = *peers.first().unwrap();
        let mut visible = peers;
        visible.remove(&removed);
        reclaim_in_write(&write, local, &visible).unwrap();
        let cache = write.open_table(schema::PROFILE_CACHE).unwrap();
        assert_eq!(cache.len().unwrap(), 3_000);
        assert!(
            cache
                .get(cache_key(local, removed).as_slice())
                .unwrap()
                .is_none()
        );
        assert!(
            cache
                .get(cache_key(local, local).as_slice())
                .unwrap()
                .is_some()
        );
        assert!(
            write
                .open_table(schema::PROFILE_SEARCH_INDEX)
                .unwrap()
                .get(index_key(local, removed, "friend").unwrap().as_slice())
                .unwrap()
                .is_none()
        );
        drop(cache);
        write.commit().unwrap();
    }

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
