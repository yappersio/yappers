//! Shared bounded request-anchor reconstruction; the anchor never supplies current permission.
use super::*;
use hub_core::{
    governance::GovernanceEnvelope,
    ids::{DeviceId, GovernanceOpId, ManifestId},
    mailbox::{request::RequestPlain, ticket::DeviceCertificate},
};
use hub_viewbase::{
    CompleteGovernance, ManifestCatalog,
    request_anchor::{RequestAnchorError, RequestAnchorSearch},
};
use std::{
    collections::BTreeMap,
    sync::{Mutex, OnceLock},
};
use zeroize::Zeroize;
#[derive(Clone, PartialEq, Eq)]
struct Key {
    account: AccountId,
    device: DeviceId,
    generation: u32,
    authorization: [u8; 32],
    heads: Vec<GovernanceOpId>,
}

/// The certified author a search is kept for; each holds at most two governance frontiers.
type Author = (AccountId, DeviceId, u32, [u8; 32]);

impl Key {
    fn author(&self) -> Author {
        (
            self.account,
            self.device,
            self.generation,
            self.authorization,
        )
    }
}
#[derive(Clone)]
enum Search {
    Binding(Result<(), RequestAnchorError>),
    Frontiers(Result<Box<RequestAnchorSearch>, RequestAnchorError>),
}
impl Search {
    fn binding(&self) -> Result<(), RequestAnchorError> {
        match self {
            Self::Binding(result) => *result,
            Self::Frontiers(result) => result.as_ref().map(|_| ()).map_err(|error| *error),
        }
    }
    fn progress(&self) -> usize {
        match self {
            Self::Frontiers(Ok(search)) => search.work().frontiers() + 1,
            Self::Frontiers(Err(_)) => 1,
            Self::Binding(_) => 0,
        }
    }
}
struct CachedKeys {
    signing_key: [u8; 32],
    encryption_key: [u8; 32],
}

impl Drop for CachedKeys {
    fn drop(&mut self) {
        self.signing_key.zeroize();
        self.encryption_key.zeroize();
    }
}

struct Cached {
    key: Key,
    keys: CachedKeys,
    search: Search,
    used: u64,
}

/// M19 3.3: the kept searches by author, with their use order, so a lookup and a keep are point
/// reads and the least recently used entry leaves first without a walk over every entry.
#[derive(Default)]
struct AnchorCache {
    used: u64,
    entries: BTreeMap<Author, Vec<Cached>>,
    order: BTreeMap<u64, Author>,
    held: usize,
}

impl AnchorCache {
    fn touch(&mut self) -> u64 {
        self.used += 1;
        self.used
    }

    /// Takes out the entry for `key` with exactly `certificate`'s keys.
    fn take(&mut self, key: &Key, certificate: &DeviceCertificate) -> Option<Cached> {
        let author = key.author();
        let entries = self.entries.get_mut(&author)?;
        let index = entries.iter().position(|entry| {
            entry.key == *key
                && entry.keys.signing_key == certificate.signing_key
                && entry.keys.encryption_key == certificate.encryption_key
        })?;
        let entry = entries.remove(index);
        if entries.is_empty() {
            self.entries.remove(&author);
        }
        self.order.remove(&entry.used);
        self.held -= 1;
        Some(entry)
    }

    /// Keeps `entry` as the most recently used one.
    fn put(&mut self, mut entry: Cached) {
        entry.used = self.touch();
        self.order.insert(entry.used, entry.key.author());
        self.entries
            .entry(entry.key.author())
            .or_default()
            .push(entry);
        self.held += 1;
    }

    /// Drops the least recently used entry of `author`, or of all when `author` is `None`.
    fn evict_oldest(&mut self, author: Option<&Author>) {
        let oldest = match author {
            Some(author) => self
                .entries
                .get(author)
                .and_then(|entries| entries.iter().map(|entry| entry.used).min()),
            None => self.order.keys().next().copied(),
        };
        let Some(used) = oldest else {
            return;
        };
        let Some(author) = self.order.remove(&used) else {
            return;
        };
        if let Some(entries) = self.entries.get_mut(&author) {
            entries.retain(|entry| entry.used != used);
            if entries.is_empty() {
                self.entries.remove(&author);
            }
        }
        self.held -= 1;
    }
}

static CACHE: OnceLock<Mutex<AnchorCache>> = OnceLock::new();

#[cfg(test)]
fn cached_account_entries(account: AccountId) -> usize {
    CACHE.get().map_or(0, |cache| {
        cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entries
            .iter()
            .filter(|(author, _)| author.0 == account)
            .map(|(_, entries)| entries.len())
            .sum()
    })
}

const CACHE_ENTRIES: usize =
    2 * (hub_core::limits::MAX_RELATIONSHIP_PEERS + hub_core::limits::ACTIVE_DEVICES);

/// Drops every cached request-anchor search and zeroizes the mailbox keys it
/// held. An account switch calls this so nothing of the account that left
/// stays in this process.
pub fn forget_process_state() {
    if let Some(cache) = CACHE.get() {
        *cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = AnchorCache::default();
    }
}
#[cfg(test)]
thread_local! { static DERIVATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
fn checkout(
    operations: &[GovernanceEnvelope],
    current: &CompleteGovernance,
    certificate: &DeviceCertificate,
    derive: bool,
) -> (Key, Search) {
    let key = Key {
        account: current.reduction().account_id,
        device: certificate.device_id,
        generation: certificate.device_generation,
        authorization: certificate.authorization_id,
        heads: current.reduction().governance_heads.clone(),
    };
    {
        let mut cache = CACHE
            .get_or_init(Mutex::default)
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(entry) = cache.take(&key, certificate) {
            let search = if derive {
                entry.search.clone()
            } else {
                Search::Binding(entry.search.binding())
            };
            cache.put(entry);
            if !derive || !matches!(search, Search::Binding(Ok(()))) {
                return (key, search);
            }
        }
    }
    if derive {
        #[cfg(test)]
        DERIVATIONS.with(|count| count.set(count.get() + 1));
        (
            key,
            Search::Frontiers(
                RequestAnchorSearch::new(operations, current, certificate).map(Box::new),
            ),
        )
    } else {
        (
            key,
            Search::Binding(
                hub_viewbase::request_anchor::validate_request_authorization(
                    operations,
                    current,
                    certificate,
                ),
            ),
        )
    }
}
fn retain(key: Key, certificate: &DeviceCertificate, mut search: Search) {
    let mut cache = CACHE
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(entry) = cache.take(&key, certificate) {
        let previous = entry.search.progress();
        let next = search.progress();
        if previous >= next {
            search = entry.search;
        }
    }
    let author = key.author();
    while cache.entries.get(&author).map_or(0, Vec::len) >= 2 {
        cache.evict_oldest(Some(&author));
    }
    if cache.held >= CACHE_ENTRIES {
        cache.evict_oldest(None);
    }
    cache.put(Cached {
        key,
        keys: CachedKeys {
            signing_key: certificate.signing_key,
            encryption_key: certificate.encryption_key,
        },
        search,
        used: 0,
    });
}
/// Historical anchor lookup outcome, independent of current request permissions.
pub enum RequestAnchorResolution {
    /// Exact signed anchor is validated and durably trusted.
    Ready,
    /// The bounded canonical candidates did not establish that exact anchor.
    Buffered,
    /// Its authorization or resolved generation is not in the complete current union.
    GovernanceUnavailable,
    /// The accepted authorization differs from the certified author.
    Unauthorized,
}
impl RequestAnchorResolution {
    fn unavailable(error: RequestAnchorError) -> Self {
        match error {
            RequestAnchorError::GovernanceUnavailable => Self::GovernanceUnavailable,
            RequestAnchorError::MissingActivation | RequestAnchorError::MissingManifest => {
                Self::Buffered
            }
            RequestAnchorError::Unauthorized => Self::Unauthorized,
        }
    }
}
impl From<RequestAnchorError> for RequestAnchorResolution {
    fn from(error: RequestAnchorError) -> Self {
        Self::unavailable(error)
    }
}
impl MailboxRepository<'_> {
    /// Memoises the certified authorization check independently of historical closure derivation.
    pub fn check_request_anchor_binding(
        &self,
        request: &RequestPlain,
        operations: &[GovernanceEnvelope],
        current: &CompleteGovernance,
    ) -> MailboxResult<Result<(), RequestAnchorError>> {
        if let Some(bytes) = &request.ext.direct_card {
            let card = decode_canonical_body::<hub_core::hub_card::HubCard>(bytes.as_slice())?;
            return Ok(
                if request.ext.author_manifest_id == Some(card.unsigned.manifest_id.into_bytes()) {
                    Ok(())
                } else {
                    Err(RequestAnchorError::Unauthorized)
                },
            );
        }
        let certificate = request.mailbox()?.certificate.decode()?;
        let (key, binding) = checkout(operations, current, &certificate, false);
        let result = binding.binding();
        retain(key, &certificate, binding);
        Ok(result)
    }
    /// Chooses the lowest accepted activation prefix only for a currently active, unfrozen author.
    pub fn canonical_request_anchor(
        &self,
        account: AccountId,
        certificate: &DeviceCertificate,
    ) -> MailboxResult<ManifestId> {
        let own = self
            .load_control_authority(account, account)?
            .ok_or(MailboxError::PendingAuthority)?;
        let manifest = own.manifest().map_err(|_| MailboxError::PendingAuthority)?;
        if own.known_revoked(certificate.device_id, certificate.device_generation)
            || !manifest
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .any(|device| {
                    device.device_id == certificate.device_id
                        && device.device_generation == certificate.device_generation
                        && device.signing_public_key.as_bytes() == &certificate.signing_key
                        && device.encryption_public_key.as_bytes() == &certificate.encryption_key
                })
        {
            return Err(MailboxError::PendingAuthority);
        }
        let current = hub_viewbase::validate_complete_governance(account, own.operations())
            .map_err(|_| MailboxError::PendingAuthority)?;
        let (key, mut search) = checkout(own.operations(), &current, certificate, true);
        let result = match &mut search {
            Search::Frontiers(Ok(search)) => search.canonical(own.operations()),
            Search::Frontiers(Err(error)) | Search::Binding(Err(error)) => Err(*error),
            Search::Binding(Ok(())) => Err(RequestAnchorError::MissingManifest),
        };
        retain(key, certificate, search);
        result
            .map(|manifest| manifest.manifest_id)
            .map_err(|_| MailboxError::PendingAuthority)
    }
    /// Reconstructs only the exact signed anchor on a catalogue/trusted-cache miss.
    pub fn resolve_request_anchor(
        &self,
        request: &RequestPlain,
        operations: &[GovernanceEnvelope],
        current: &CompleteGovernance,
        catalog: &mut ManifestCatalog,
    ) -> MailboxResult<RequestAnchorResolution> {
        let anchor = ManifestId::from_bytes(
            request
                .ext
                .author_manifest_id
                .ok_or(MailboxError::InvalidInput("request author anchor missing"))?,
        );
        let binding = self.check_request_anchor_binding(request, operations, current)?;
        if let Err(error) = binding {
            return Ok(RequestAnchorResolution::unavailable(error));
        }
        if catalog.manifest(anchor).is_some() {
            return Ok(RequestAnchorResolution::Ready);
        }
        let historical = self
            .store
            .manifests()
            .get_trusted(request.sender, anchor)
            .map_err(|_| MailboxError::PendingAuthority)?;
        let historical = if let Some(manifest) = historical {
            manifest
        } else if let Some(bytes) = &request.ext.direct_card {
            let card = decode_canonical_body::<hub_core::hub_card::HubCard>(bytes.as_slice())?;
            let Some(proof) = &card.unsigned.inline_manifest_proof else {
                return Ok(RequestAnchorResolution::Buffered);
            };
            let proof = decode_canonical_body::<hub_core::manifest::ManifestGovernanceProof>(
                proof.as_slice(),
            )?;
            let manifest = proof.manifest.decode()?;
            hub_crypto::check_hub_card(&card, &manifest)?;
            manifest
        } else {
            let certificate = request.mailbox()?.certificate.decode()?;
            let (key, mut search) = checkout(operations, current, &certificate, true);
            let result = match &mut search {
                Search::Frontiers(Ok(search)) => search.matching(operations, anchor),
                Search::Frontiers(Err(error)) | Search::Binding(Err(error)) => Err(*error),
                Search::Binding(Ok(())) => Err(RequestAnchorError::MissingManifest),
            };
            retain(key, &certificate, search);
            match result {
                Ok(manifest) => manifest,
                Err(error) => return Ok(RequestAnchorResolution::unavailable(error)),
            }
        };
        let latest = current
            .authority_snapshot()
            .map_err(|_| MailboxError::PendingAuthority)?;
        catalog
            .validate_and_insert_from_trusted_anchor(&historical, latest.manifest().manifest_id)
            .map_err(|_| MailboxError::PendingAuthority)?;
        let validated = catalog
            .validated_manifest(anchor)
            .ok_or(MailboxError::PendingAuthority)?;
        self.store
            .manifests()
            .put_trusted(&validated)
            .map_err(|_| MailboxError::PendingAuthority)?;
        Ok(RequestAnchorResolution::Ready)
    }
}

#[cfg(test)]
mod tests;
