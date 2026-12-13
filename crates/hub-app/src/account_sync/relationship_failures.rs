//! Test round 2026-10-15 #32/#43: a relationship document a sibling's pass cannot apply is
//! skipped, not the whole pass. Process-local only: the signed documents stay where they are,
//! and the next pass fetches them again once the retry is due or anything about them changed.
use hub_core::{
    device_catalog::CatalogEntry,
    ids::{AccountId, DeviceId, DocumentId, ManifestId},
    peer_governance::PeerGovernanceFrontier,
};
use std::{
    collections::BTreeMap,
    sync::{Mutex, PoisonError},
    time::Duration,
};
use tokio::time::Instant;

pub(crate) type RelationshipSyncKey = (AccountId, DeviceId, u32, DocumentId);
/// Every document of every sibling route, so a full map only evicts the soonest retry.
const MAX_FAILURES: usize =
    hub_core::device_catalog::MAX_CATALOG_ENTRIES * hub_core::limits::ACTIVE_DEVICES;
const RETRY_BASE: Duration = Duration::from_secs(2);
const RETRY_CAP: Duration = Duration::from_secs(300);

struct Failure {
    fingerprint: [u8; 32],
    attempts: u32,
    retry_at: Instant,
}

#[derive(Default)]
pub(crate) struct RelationshipSyncFailures {
    failures: Mutex<BTreeMap<RelationshipSyncKey, Failure>>,
}

impl RelationshipSyncFailures {
    /// Whether this pass tries the document: never failed, its retry is due, or its
    /// fingerprint (heads, manifests, peer authority, a local repair) changed.
    pub(crate) fn should_attempt(
        &self,
        key: RelationshipSyncKey,
        fingerprint: [u8; 32],
        now: Instant,
    ) -> bool {
        let failures = self.failures.lock().unwrap_or_else(PoisonError::into_inner);
        failures
            .get(&key)
            .is_none_or(|failure| failure.fingerprint != fingerprint || now >= failure.retry_at)
    }

    /// Records a rejection; returns whether it is new, so it is logged once per change.
    pub(crate) fn reject(
        &self,
        key: RelationshipSyncKey,
        fingerprint: [u8; 32],
        now: Instant,
    ) -> bool {
        let mut failures = self.failures.lock().unwrap_or_else(PoisonError::into_inner);
        let previous = failures
            .get(&key)
            .filter(|failure| failure.fingerprint == fingerprint)
            .map(|failure| failure.attempts);
        let attempts = previous.map_or(1, |attempts| attempts.saturating_add(1));
        if failures.len() >= MAX_FAILURES
            && !failures.contains_key(&key)
            && let Some(soonest) = failures
                .iter()
                .min_by_key(|(_, failure)| failure.retry_at)
                .map(|(key, _)| *key)
        {
            failures.remove(&soonest);
        }
        let delay = crate::backoff::capped_doubling(attempts, RETRY_BASE, 8, RETRY_CAP);
        failures.insert(
            key,
            Failure {
                fingerprint,
                attempts,
                retry_at: now + delay,
            },
        );
        previous.is_none()
    }

    pub(crate) fn succeeded(&self, key: RelationshipSyncKey) {
        self.failures
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&key);
    }
}

/// What a rejected document's retry depends on; any change retries at once.
pub(crate) fn fingerprint(
    local: Option<&CatalogEntry>,
    remote: Option<&CatalogEntry>,
    manifest: ManifestId,
    peer_frontier: Option<&PeerGovernanceFrontier>,
    repair_epoch: u64,
) -> [u8; 32] {
    let mut digest = blake3::Hasher::new();
    digest.update(manifest.as_bytes());
    digest.update(&repair_epoch.to_be_bytes());
    match peer_frontier {
        Some(frontier) => {
            digest.update(&[1]);
            digest.update(&frontier.revision.to_be_bytes());
            digest.update(frontier.evidence_set_hash.as_bytes());
            digest.update(&[u8::from(frontier.refresh_required)]);
        }
        None => {
            digest.update(&[0]);
        }
    }
    for entry in [local, remote] {
        match entry {
            Some(entry) => {
                digest.update(&(entry.heads.len() as u64).to_be_bytes());
                for head in entry.heads.as_slice() {
                    digest.update(head);
                }
            }
            None => {
                digest.update(&u64::MAX.to_be_bytes());
            }
        }
    }
    *digest.finalize().as_bytes()
}

/// Only conflicts can be fixed by preparing a new merge against current evidence.
pub(super) fn is_conflict(error: &crate::sync::DeviceSyncNetworkError) -> bool {
    use crate::sync::{
        DeviceSyncNetworkError, RelationshipDocumentRegistryError, RelationshipSyncSessionError,
    };
    let registry = match error {
        DeviceSyncNetworkError::RemoteError { code, detail }
            if *code == hub_core::wire::DeviceSyncErrorCode::CONFLICT
                && *detail == crate::sync::DeviceSyncErrorDetail::PeerStateChanged =>
        {
            return true;
        }
        // The local account document can race its inbound sibling pass in
        // exactly the same way as a relationship document or the remote CAS.
        DeviceSyncNetworkError::Session(error) => {
            return matches!(
                error.as_ref(),
                crate::sync::DocumentSyncSessionError::PeerStateChanged { .. }
            );
        }
        DeviceSyncNetworkError::RelationshipRegistry(error) => Some(error.as_ref()),
        DeviceSyncNetworkError::RelationshipSession(error) => match error.as_ref() {
            RelationshipSyncSessionError::PeerStateChanged { .. } => return true,
            RelationshipSyncSessionError::Registry(error) => Some(error.as_ref()),
            _ => None,
        },
        _ => None,
    };
    matches!(
        registry,
        Some(RelationshipDocumentRegistryError::RelationshipStore(
            hub_store::RelationshipStoreError::RetirementCasConflict
                | hub_store::RelationshipStoreError::PublicationCasConflict
        ))
    )
}

/// Local I/O and raced projections retry the pass; rejected peer data stays isolated.
pub(crate) fn is_local_failure(error: &crate::sync::DeviceSyncNetworkError) -> bool {
    if is_conflict(error) {
        return true;
    }
    let mut cause: &(dyn std::error::Error + 'static) = error;
    loop {
        if cause.is::<std::io::Error>()
            || cause.is::<redb::StorageError>()
            || cause.is::<redb::TransactionError>()
            || cause.is::<redb::CommitError>()
            || cause.is::<redb::DatabaseError>()
            || cause.is::<redb::TableError>()
        {
            return true;
        }
        match cause.source() {
            Some(source) => cause = source,
            None => return false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(document: u8) -> RelationshipSyncKey {
        (
            AccountId::from_bytes([1; 32]),
            DeviceId::from_bytes([2; 32]),
            1,
            DocumentId::from_bytes([document; 32]),
        )
    }

    #[test]
    fn local_retirement_and_sync_cas_races_do_not_enter_peer_rejection_backoff() {
        use crate::sync::{
            DeviceSyncNetworkError, RelationshipDocumentRegistryError, RelationshipSyncSessionError,
        };
        for conflict in [
            hub_store::RelationshipStoreError::RetirementCasConflict,
            hub_store::RelationshipStoreError::PublicationCasConflict,
        ] {
            let registry = RelationshipDocumentRegistryError::RelationshipStore(conflict);
            assert!(is_local_failure(
                &DeviceSyncNetworkError::RelationshipRegistry(Box::new(registry))
            ));
        }
        assert!(is_local_failure(
            &DeviceSyncNetworkError::RelationshipSession(Box::new(
                RelationshipSyncSessionError::from(
                    RelationshipDocumentRegistryError::RelationshipStore(
                        hub_store::RelationshipStoreError::PublicationCasConflict,
                    )
                ),
            ))
        ));
        let peer_state = DeviceSyncNetworkError::RelationshipSession(Box::new(
            RelationshipSyncSessionError::PeerStateChanged {
                expected: Some(1),
                actual: Some(2),
            },
        ));
        assert!(is_local_failure(&peer_state));
        assert!(is_local_failure(&DeviceSyncNetworkError::RemoteError {
            code: hub_core::wire::DeviceSyncErrorCode::CONFLICT,
            detail: crate::sync::DeviceSyncErrorDetail::PeerStateChanged,
        }));
        assert!(!is_local_failure(&DeviceSyncNetworkError::InvalidTarget));
    }

    /// AP-3: a held peer's document is skipped alone; it never aborts the account-sync pass.
    #[test]
    fn a_held_peer_skips_its_document_only() {
        use crate::sync::{DeviceSyncNetworkError, RelationshipDocumentRegistryError};
        let registry = RelationshipDocumentRegistryError::RelationshipStore(
            hub_store::RelationshipStoreError::PeerHeld,
        );
        assert!(!is_local_failure(
            &DeviceSyncNetworkError::RelationshipRegistry(Box::new(registry))
        ));
    }

    #[test]
    fn a_rejected_document_backs_off_alone_and_retries_at_once_when_it_changes() {
        let failures = RelationshipSyncFailures::default();
        let now = Instant::now();
        assert!(failures.reject(key(3), [1; 32], now));
        // Unchanged: 2 s, then 4 s, capped at 300 s, logged once.
        assert!(!failures.should_attempt(key(3), [1; 32], now + Duration::from_secs(1)));
        assert!(failures.should_attempt(key(3), [1; 32], now + Duration::from_secs(2)));
        assert!(!failures.reject(key(3), [1; 32], now));
        assert!(!failures.should_attempt(key(3), [1; 32], now + Duration::from_secs(3)));
        for _ in 0..20 {
            failures.reject(key(3), [1; 32], now);
        }
        assert!(!failures.should_attempt(key(3), [1; 32], now + Duration::from_secs(299)));
        assert!(failures.should_attempt(key(3), [1; 32], now + Duration::from_secs(300)));
        // A healthy document of the same pass is not delayed.
        assert!(failures.should_attempt(key(4), [1; 32], now));
        // New heads, manifest, peer authority or a repair: tried again now.
        assert!(failures.should_attempt(key(3), [2; 32], now));
        failures.succeeded(key(3));
        assert!(failures.should_attempt(key(3), [1; 32], now));
    }
}
