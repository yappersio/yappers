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
    collections::VecDeque,
    sync::{Mutex, OnceLock},
};
#[derive(Clone, PartialEq, Eq)]
struct Key {
    account: AccountId,
    device: DeviceId,
    generation: u32,
    authorization: [u8; 32],
    heads: Vec<GovernanceOpId>,
}
type Search = Result<RequestAnchorSearch, RequestAnchorError>;
struct Cached {
    key: Key,
    signing_key: [u8; 32],
    encryption_key: [u8; 32],
    search: Search,
}
static CACHE: OnceLock<Mutex<VecDeque<Cached>>> = OnceLock::new();
const CACHE_ENTRIES: usize = 256;
#[cfg(test)]
thread_local! { static DERIVATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
fn checkout(
    operations: &[GovernanceEnvelope],
    current: &CompleteGovernance,
    certificate: &DeviceCertificate,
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
        cache.retain(|entry| {
            entry.key.account != key.account
                || entry.key.device != key.device
                || entry.key.generation != key.generation
                || entry.key.authorization != key.authorization
                || entry.key.heads == key.heads
        });
        if let Some(index) = cache.iter().position(|entry| {
            entry.key == key
                && entry.signing_key == certificate.signing_key
                && entry.encryption_key == certificate.encryption_key
        }) && let Some(entry) = cache.remove(index)
        {
            let search = entry.search.clone();
            cache.push_back(entry);
            return (key, search);
        }
    }
    #[cfg(test)]
    DERIVATIONS.with(|count| count.set(count.get() + 1));
    (
        key,
        RequestAnchorSearch::new(operations, current, certificate),
    )
}
fn retain(key: Key, certificate: &DeviceCertificate, mut search: Search) {
    let mut cache = CACHE
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(index) = cache.iter().position(|entry| {
        entry.key == key
            && entry.signing_key == certificate.signing_key
            && entry.encryption_key == certificate.encryption_key
    }) && let Some(entry) = cache.remove(index)
    {
        let previous = entry
            .search
            .as_ref()
            .map_or(0, |search| search.work().frontiers());
        let next = search
            .as_ref()
            .map_or(0, |search| search.work().frontiers());
        if previous >= next {
            search = entry.search;
        }
    }
    if cache.len() == CACHE_ENTRIES {
        cache.pop_front();
    }
    cache.push_back(Cached {
        key,
        signing_key: certificate.signing_key,
        encryption_key: certificate.encryption_key,
        search,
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
impl MailboxRepository<'_> {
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
        let (key, mut search) = checkout(own.operations(), &current, certificate);
        let result = match &mut search {
            Ok(search) => search.canonical(own.operations()),
            Err(error) => Err(*error),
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
        let certificate = request.certificate.decode()?;
        let (key, mut search) = checkout(operations, current, &certificate);
        if let Err(error) = &search {
            let result = RequestAnchorResolution::unavailable(*error);
            retain(key, &certificate, search);
            return Ok(result);
        }
        let known = catalog.manifest(anchor).is_some();
        let historical = if known {
            None
        } else {
            self.store
                .manifests()
                .get_trusted(request.sender, anchor)
                .map_err(|_| MailboxError::PendingAuthority)?
        };
        if known {
            retain(key, &certificate, search);
            return Ok(RequestAnchorResolution::Ready);
        }
        let historical = if let Some(manifest) = historical {
            manifest
        } else {
            let result = match &mut search {
                Ok(search) => search.matching(operations, anchor),
                Err(error) => Err(*error),
            };
            match result {
                Ok(manifest) => manifest,
                Err(error) => {
                    retain(key, &certificate, search);
                    return Ok(RequestAnchorResolution::unavailable(error));
                }
            }
        };
        retain(key, &certificate, search);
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
