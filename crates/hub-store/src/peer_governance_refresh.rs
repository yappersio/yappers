use std::collections::BTreeSet;

use hub_core::{
    governance::RootGovernanceEnvelope,
    ids::{
        AccountId, DeviceId, GovernanceOpId, ManifestId, PeerGovernanceClosureId,
        PeerGovernanceRequestId,
    },
    peer_governance::{
        PeerGovernanceEvidenceEntry, PeerGovernanceEvidenceSetHashBody,
        derive_peer_governance_envelope_digest, derive_peer_governance_evidence_set_hash,
    },
    peer_governance_exchange::{
        PeerGovernanceClosureIdBody, PeerGovernancePage, PeerGovernanceRequest,
        derive_peer_governance_closure_id,
    },
    wire::WireVersion,
};
use hub_crypto::verify_governance_operation_crypto;
use hub_viewbase::{ManifestCatalog, validate_complete_governance};
use redb::{ReadableDatabase, ReadableTable, WriteTransaction};
use serde::{Deserialize, Serialize};

use crate::{
    ManifestStoreError, Store, StoreError,
    governance::persisted_frontier_in_write,
    manifest::put_trusted_in_write,
    peer_governance::{PeerGovernanceStoreError, mark_refresh_required_in_write, merge_in_write},
    repository_usage, schema,
};

mod audit;
mod persistence;
pub(crate) use audit::audit;
use persistence::*;
pub(crate) use persistence::{refresh_exists_in_read, refresh_exists_in_write};

const REFRESH_KEY_BYTES: usize = 64;
const STAGING_KEY_BYTES: usize = 128;
const MAX_REFRESHES_PER_ACCOUNT: u32 = 512;
const MAX_STAGED_RECORDS_PER_ACCOUNT: u64 = 100_000;
const MAX_STAGED_BYTES_PER_ACCOUNT: u64 = 512 * 1024 * 1024;
const MAX_STAGED_RECORDS_PER_DIRECTORY: u64 = 200_000;
const MAX_STAGED_BYTES_PER_DIRECTORY: u64 = 1024 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PeerGovernanceRefreshState(u16);

impl PeerGovernanceRefreshState {
    pub const RECEIVING: Self = Self(1);
    pub const VALIDATING: Self = Self(2);

    fn is_known(self) -> bool {
        matches!(self, Self::RECEIVING | Self::VALIDATING)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerGovernanceRefresh {
    pub version: WireVersion,
    pub local_account: AccountId,
    pub peer_account: AccountId,
    pub request: PeerGovernanceRequest,
    pub responder_device_id: Option<DeviceId>,
    pub responder_device_generation: Option<u32>,
    pub responder_manifest_id: Option<ManifestId>,
    pub closure_id: Option<PeerGovernanceClosureId>,
    pub next_page_index: u32,
    pub last_cursor: Option<GovernanceOpId>,
    pub staged_record_count: u64,
    pub staged_bytes: u64,
    pub state: PeerGovernanceRefreshState,
}

impl PeerGovernanceRefresh {
    fn validate(&self) -> Result<(), PeerGovernanceRefreshStoreError> {
        let request = &self.request.unsigned;
        self.request
            .validate_shape()
            .map_err(|_| PeerGovernanceRefreshStoreError::InvalidRequest)?;
        if self.local_account == self.peer_account
            || request.local_account != self.local_account
            || request.peer_account != self.peer_account
            || !self.state.is_known()
            || self.staged_record_count > MAX_STAGED_RECORDS_PER_ACCOUNT
            || self.staged_bytes > MAX_STAGED_BYTES_PER_ACCOUNT
        {
            return Err(PeerGovernanceRefreshStoreError::Corrupt);
        }
        let option_count = [
            self.responder_device_id.is_some(),
            self.responder_device_generation.is_some(),
            self.responder_manifest_id.is_some(),
            self.closure_id.is_some(),
        ]
        .into_iter()
        .filter(|present| *present)
        .count();
        if option_count != 0 && option_count != 4 {
            return Err(PeerGovernanceRefreshStoreError::Corrupt);
        }
        if option_count == 0 {
            if self.next_page_index != 0
                || self.last_cursor.is_some()
                || self.staged_record_count != 0
                || self.staged_bytes != 0
                || self.state != PeerGovernanceRefreshState::RECEIVING
            {
                return Err(PeerGovernanceRefreshStoreError::Corrupt);
            }
        } else if self.next_page_index == 0
            || self.responder_device_generation == Some(0)
            || self.last_cursor.is_none()
        {
            return Err(PeerGovernanceRefreshStoreError::Corrupt);
        }
        Ok(())
    }
}

pub struct PeerGovernanceRefreshRepository<'store> {
    store: &'store Store,
}

impl<'store> PeerGovernanceRefreshRepository<'store> {
    pub(crate) const fn new(store: &'store Store) -> Self {
        Self { store }
    }

    pub fn begin(
        &self,
        request: PeerGovernanceRequest,
    ) -> Result<PeerGovernanceRefresh, PeerGovernanceRefreshStoreError> {
        request
            .validate_shape()
            .map_err(|_| PeerGovernanceRefreshStoreError::InvalidRequest)?;
        let local = request.unsigned.local_account;
        let peer = request.unsigned.peer_account;
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable(&mut write)?;

        let stale = marker_in_write(&write, local, peer)?;
        let mut account_usage = account_usage(&write, local)?;
        let mut directory_usage = directory_usage(&write)?;
        if let Some(stale) = stale {
            remove_staging(&write, &stale, &mut account_usage, &mut directory_usage)?;
        } else {
            account_usage.refresh_count = account_usage
                .refresh_count
                .checked_add(1)
                .filter(|count| *count <= MAX_REFRESHES_PER_ACCOUNT)
                .ok_or(PeerGovernanceRefreshStoreError::QuotaExceeded)?;
            directory_usage.refresh_count = directory_usage
                .refresh_count
                .checked_add(1)
                .ok_or(PeerGovernanceRefreshStoreError::QuotaExceeded)?;
        }

        mark_refresh_required_in_write(&write, local, peer)?;
        let marker = PeerGovernanceRefresh {
            version: WireVersion::new(),
            local_account: local,
            peer_account: peer,
            request,
            responder_device_id: None,
            responder_device_generation: None,
            responder_manifest_id: None,
            closure_id: None,
            next_page_index: 0,
            last_cursor: None,
            staged_record_count: 0,
            staged_bytes: 0,
            state: PeerGovernanceRefreshState::RECEIVING,
        };
        put_marker(&write, &marker)?;
        persist_usage(&write, &account_usage, &directory_usage)?;
        write.commit().map_err(StoreError::from)?;
        Ok(marker)
    }

    pub fn stage_page(
        &self,
        page: &PeerGovernancePage,
    ) -> Result<PeerGovernanceRefresh, PeerGovernanceRefreshStoreError> {
        page.validate_shape()
            .map_err(|_| PeerGovernanceRefreshStoreError::InvalidPage)?;
        let local = page.unsigned.local_account;
        let peer = page.unsigned.peer_account;
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable(&mut write)?;
        let mut marker = marker_in_write(&write, local, peer)?
            .ok_or(PeerGovernanceRefreshStoreError::RefreshNotFound)?;
        validate_page_continuity(&marker, page)?;

        let mut account_usage = account_usage(&write, local)?;
        let mut directory_usage = directory_usage(&write)?;
        let request_id = marker.request.request_id;
        let mut staged = write
            .open_table(schema::PEER_GOVERNANCE_STAGING)
            .map_err(StoreError::from)?;
        for envelope in page.unsigned.envelopes.as_slice() {
            verify_governance_operation_crypto(peer, envelope)
                .map_err(|_| PeerGovernanceRefreshStoreError::InvalidEvidence)?;
            let operation_id = envelope.unsigned.governance_op_id;
            let key = staging_key(local, peer, request_id, operation_id);
            let bytes = encode_exact(envelope)?;
            match staged.get(key.as_slice()).map_err(StoreError::from)? {
                Some(existing) if existing.value() == bytes.as_slice() => continue,
                Some(_) => return Err(PeerGovernanceRefreshStoreError::ConflictingEvidence),
                None => {}
            }
            add_staging_usage(
                &mut account_usage,
                &mut directory_usage,
                u64::try_from(bytes.len())
                    .map_err(|_| PeerGovernanceRefreshStoreError::QuotaExceeded)?,
            )?;
            staged
                .insert(key.as_slice(), bytes.as_slice())
                .map_err(StoreError::from)?;
            marker.staged_record_count = marker
                .staged_record_count
                .checked_add(1)
                .ok_or(PeerGovernanceRefreshStoreError::QuotaExceeded)?;
            marker.staged_bytes = marker
                .staged_bytes
                .checked_add(
                    u64::try_from(bytes.len())
                        .map_err(|_| PeerGovernanceRefreshStoreError::QuotaExceeded)?,
                )
                .ok_or(PeerGovernanceRefreshStoreError::QuotaExceeded)?;
        }
        drop(staged);

        if marker.next_page_index == 0 {
            marker.responder_device_id = Some(page.unsigned.responder_device_id);
            marker.responder_device_generation = Some(page.unsigned.responder_device_generation);
            marker.responder_manifest_id = Some(page.unsigned.responder_manifest_id);
            marker.closure_id = Some(page.unsigned.closure_id);
        }
        marker.next_page_index = marker
            .next_page_index
            .checked_add(1)
            .ok_or(PeerGovernanceRefreshStoreError::PageIndexExhausted)?;
        marker.last_cursor = page
            .unsigned
            .envelopes
            .as_slice()
            .last()
            .map(|envelope| envelope.unsigned.governance_op_id);
        marker.state = if page.unsigned.complete {
            PeerGovernanceRefreshState::VALIDATING
        } else {
            PeerGovernanceRefreshState::RECEIVING
        };
        marker.validate()?;
        put_marker(&write, &marker)?;
        persist_usage(&write, &account_usage, &directory_usage)?;
        write.commit().map_err(StoreError::from)?;
        Ok(marker)
    }

    pub fn complete(
        &self,
        local: AccountId,
        peer: AccountId,
        closure: &PeerGovernanceClosureIdBody,
        expected_local_governance_frontier: &[GovernanceOpId],
    ) -> Result<ManifestId, PeerGovernanceRefreshStoreError> {
        closure
            .validate_shape()
            .map_err(|_| PeerGovernanceRefreshStoreError::InvalidClosure)?;
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable(&mut write)?;
        let marker = marker_in_write(&write, local, peer)?
            .ok_or(PeerGovernanceRefreshStoreError::RefreshNotFound)?;
        if marker.state != PeerGovernanceRefreshState::VALIDATING
            || closure.local_account != local
            || closure.peer_account != peer
            || closure.target_manifest_id != marker.request.unsigned.target_manifest_id
            || closure.target_governance_op_ids != marker.request.unsigned.target_governance_op_ids
            || marker.closure_id
                != Some(
                    derive_peer_governance_closure_id(closure)
                        .map_err(|_| PeerGovernanceRefreshStoreError::InvalidClosure)?,
                )
            || closure.record_count != marker.staged_record_count
        {
            return Err(PeerGovernanceRefreshStoreError::InvalidClosure);
        }

        let operations = load_staging(&write, &marker)?;
        let hash = evidence_set_hash(local, peer, &operations)?;
        if hash != closure.evidence_set_hash
            || u64::try_from(operations.len())
                .map_err(|_| PeerGovernanceRefreshStoreError::InvalidClosure)?
                != closure.record_count
        {
            return Err(PeerGovernanceRefreshStoreError::InvalidClosure);
        }
        let operation_ids = operations
            .iter()
            .map(|operation| operation.unsigned.governance_op_id)
            .collect::<BTreeSet<_>>();
        if closure
            .target_governance_op_ids
            .as_slice()
            .iter()
            .any(|target| !operation_ids.contains(target))
        {
            return Err(PeerGovernanceRefreshStoreError::MissingTarget);
        }
        for operation in &operations {
            verify_governance_operation_crypto(peer, operation)
                .map_err(|_| PeerGovernanceRefreshStoreError::InvalidEvidence)?;
        }
        let complete = validate_complete_governance(peer, &operations)
            .map_err(|_| PeerGovernanceRefreshStoreError::InvalidEvidence)?;
        let authority = complete
            .authority_snapshot()
            .map_err(|_| PeerGovernanceRefreshStoreError::InvalidEvidence)?;
        let manifest_id = authority.manifest().manifest_id;
        if manifest_id != closure.target_manifest_id {
            return Err(PeerGovernanceRefreshStoreError::TargetManifestMismatch);
        }
        let mut catalog = ManifestCatalog::new();
        catalog.validate_and_insert(authority.manifest(), &operations)?;
        let validated_manifest = catalog
            .validated_manifest(manifest_id)
            .ok_or(PeerGovernanceRefreshStoreError::InvalidEvidence)?;

        let actual_local_governance_frontier = persisted_frontier_in_write(&write, local)?;
        if actual_local_governance_frontier != expected_local_governance_frontier {
            return Err(PeerGovernanceRefreshStoreError::LocalAuthorityChanged {
                expected: expected_local_governance_frontier.to_vec(),
                actual: actual_local_governance_frontier,
            });
        }
        merge_in_write(&write, local, peer, &operations)?;
        put_trusted_in_write(&write, &validated_manifest)?;
        crate::account_view::invalidate_in_write(&write, local)?;
        let mut account_usage = account_usage(&write, local)?;
        let mut directory_usage = directory_usage(&write)?;
        remove_staging(&write, &marker, &mut account_usage, &mut directory_usage)?;
        account_usage.refresh_count = account_usage
            .refresh_count
            .checked_sub(1)
            .ok_or(PeerGovernanceRefreshStoreError::Corrupt)?;
        directory_usage.refresh_count = directory_usage
            .refresh_count
            .checked_sub(1)
            .ok_or(PeerGovernanceRefreshStoreError::Corrupt)?;
        write
            .open_table(schema::PEER_GOVERNANCE_REFRESH)
            .map_err(StoreError::from)?
            .remove(refresh_key(local, peer).as_slice())
            .map_err(StoreError::from)?;
        persist_usage(&write, &account_usage, &directory_usage)?;
        write.commit().map_err(StoreError::from)?;
        Ok(manifest_id)
    }

    pub fn marker(
        &self,
        local: AccountId,
        peer: AccountId,
    ) -> Result<Option<PeerGovernanceRefresh>, PeerGovernanceRefreshStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        read.open_table(schema::PEER_GOVERNANCE_REFRESH)
            .map_err(StoreError::from)?
            .get(refresh_key(local, peer).as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_marker(value.value()))
            .transpose()
    }

    pub fn refresh_required(
        &self,
        local: AccountId,
        peer: AccountId,
    ) -> Result<bool, PeerGovernanceRefreshStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let marker = read
            .open_table(schema::PEER_GOVERNANCE_REFRESH)
            .map_err(StoreError::from)?
            .get(refresh_key(local, peer).as_slice())
            .map_err(StoreError::from)?
            .is_some();
        Ok(marker)
    }
}

fn validate_page_continuity(
    marker: &PeerGovernanceRefresh,
    page: &PeerGovernancePage,
) -> Result<(), PeerGovernanceRefreshStoreError> {
    let request = &marker.request;
    let unsigned = &page.unsigned;
    if marker.state != PeerGovernanceRefreshState::RECEIVING
        || unsigned.request_id != request.request_id
        || unsigned.request_nonce != request.unsigned.request_nonce
        || unsigned.local_account != marker.local_account
        || unsigned.peer_account != marker.peer_account
        || unsigned.target_manifest_id != request.unsigned.target_manifest_id
        || unsigned.initiator_endpoint_id != request.unsigned.initiator_endpoint_id
        || unsigned.responder_endpoint_id != request.unsigned.responder_endpoint_id
        || unsigned.page_index != marker.next_page_index
        || unsigned.envelopes.len() > request.unsigned.limit as usize
    {
        return Err(PeerGovernanceRefreshStoreError::PageContinuity);
    }
    if marker.next_page_index == 0 {
        if marker.responder_device_id.is_some() {
            return Err(PeerGovernanceRefreshStoreError::Corrupt);
        }
    } else if marker.responder_device_id != Some(unsigned.responder_device_id)
        || marker.responder_device_generation != Some(unsigned.responder_device_generation)
        || marker.responder_manifest_id != Some(unsigned.responder_manifest_id)
        || marker.closure_id != Some(unsigned.closure_id)
        || unsigned
            .envelopes
            .as_slice()
            .first()
            .is_none_or(|first| Some(first.unsigned.governance_op_id) <= marker.last_cursor)
    {
        return Err(PeerGovernanceRefreshStoreError::PageContinuity);
    }
    Ok(())
}

fn evidence_set_hash(
    local: AccountId,
    peer: AccountId,
    operations: &[RootGovernanceEnvelope],
) -> Result<hub_core::ids::PeerGovernanceEvidenceSetHash, PeerGovernanceRefreshStoreError> {
    let entries = operations
        .iter()
        .map(|operation| {
            Ok(PeerGovernanceEvidenceEntry {
                governance_op_id: operation.unsigned.governance_op_id,
                envelope_digest: derive_peer_governance_envelope_digest(operation)
                    .map_err(|_| PeerGovernanceRefreshStoreError::InvalidEvidence)?,
            })
        })
        .collect::<Result<Vec<_>, PeerGovernanceRefreshStoreError>>()?;
    let body = PeerGovernanceEvidenceSetHashBody::new(local, peer, entries)
        .map_err(|_| PeerGovernanceRefreshStoreError::InvalidEvidence)?;
    derive_peer_governance_evidence_set_hash(&body)
        .map_err(|_| PeerGovernanceRefreshStoreError::InvalidEvidence)
}

#[derive(Debug, thiserror::Error)]
pub enum PeerGovernanceRefreshStoreError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    PeerGovernance(#[from] PeerGovernanceStoreError),
    #[error(transparent)]
    ManifestCatalog(#[from] hub_viewbase::ManifestCatalogError),
    #[error(transparent)]
    ManifestStore(#[from] ManifestStoreError),
    #[error(transparent)]
    Governance(#[from] crate::GovernanceStoreError),
    #[error("peer-governance refresh request is invalid")]
    InvalidRequest,
    #[error("peer-governance refresh page is invalid")]
    InvalidPage,
    #[error("peer-governance refresh page is not contiguous")]
    PageContinuity,
    #[error("peer-governance refresh closure is invalid")]
    InvalidClosure,
    #[error("peer-governance refresh target is absent")]
    MissingTarget,
    #[error("peer-governance refresh target manifest mismatches derived governance")]
    TargetManifestMismatch,
    #[error("peer-governance refresh does not exist")]
    RefreshNotFound,
    #[error("local governance authority changed: expected {expected:?}, actual {actual:?}")]
    LocalAuthorityChanged {
        expected: Vec<GovernanceOpId>,
        actual: Vec<GovernanceOpId>,
    },
    #[error("peer-governance refresh evidence is invalid")]
    InvalidEvidence,
    #[error("peer-governance refresh evidence conflicts with staged bytes")]
    ConflictingEvidence,
    #[error("peer-governance refresh quota exceeded")]
    QuotaExceeded,
    #[error("peer-governance refresh page index exhausted")]
    PageIndexExhausted,
    #[error("peer-governance refresh canonical bytes are invalid")]
    Canonical,
    #[error("peer-governance refresh repository is corrupt")]
    Corrupt,
}
