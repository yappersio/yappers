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
    peer_governance::{
        PeerGovernanceDeltaApplyError, PeerGovernanceDeltaPrepareError, PeerGovernanceStoreError,
        PreparedPeerGovernanceDelta, clear_refresh_required_in_write,
        mark_refresh_required_in_write,
    },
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

#[derive(Clone, Debug, PartialEq, Eq)]
struct RefreshRawGuard {
    key: Vec<u8>,
    expected: Option<Vec<u8>>,
    proposed: Option<Vec<u8>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PreparedRefreshCompletion {
    local: AccountId,
    peer: AccountId,
    manifest_id: ManifestId,
    marker: RefreshRawGuard,
    staging: Vec<RefreshRawGuard>,
    local_frontier: RefreshRawGuard,
    expected_local_frontier: Vec<GovernanceOpId>,
    account_usage: RefreshRawGuard,
    directory_usage: RefreshRawGuard,
    governance: PreparedPeerGovernanceDelta,
    digest: [u8; 32],
}

pub(crate) struct PreparedContactRefreshCleanup {
    marker: RefreshRawGuard,
    staged: Vec<RefreshRawGuard>,
    refresh: Option<PeerGovernanceRefresh>,
    digest: [u8; 32],
}

impl PreparedContactRefreshCleanup {
    pub(crate) const fn digest(&self) -> &[u8; 32] {
        &self.digest
    }

    pub(crate) fn require_covered_governance(
        &self,
        governance: &hub_viewbase::ValidatedGovernanceClosure,
    ) -> Result<(), PeerGovernanceRefreshStoreError> {
        if let Some(marker) = &self.refresh {
            let operations = governance
                .operations()
                .iter()
                .map(|operation| (operation.unsigned.governance_op_id, operation))
                .collect::<std::collections::BTreeMap<_, _>>();
            if marker
                .request
                .unsigned
                .target_governance_op_ids
                .as_slice()
                .iter()
                .any(|target| !operations.contains_key(target))
            {
                return Err(PeerGovernanceRefreshStoreError::InvalidEvidence);
            }
            for guard in &self.staged {
                let raw = guard
                    .expected
                    .as_deref()
                    .ok_or(PeerGovernanceRefreshStoreError::Corrupt)?;
                let staged: RootGovernanceEnvelope = decode_exact(raw)?;
                let Some(operation) = operations.get(&staged.unsigned.governance_op_id) else {
                    return Err(PeerGovernanceRefreshStoreError::InvalidEvidence);
                };
                if encode_exact(*operation)? != raw {
                    return Err(PeerGovernanceRefreshStoreError::InvalidEvidence);
                }
            }
        }
        Ok(())
    }
}

pub(crate) fn prepare_contact_refresh_cleanup_in_read(
    read: &redb::ReadTransaction,
    local: AccountId,
    peer: AccountId,
) -> Result<PreparedContactRefreshCleanup, PeerGovernanceRefreshStoreError> {
    let key = refresh_key(local, peer).to_vec();
    let raw = read
        .open_table(schema::PEER_GOVERNANCE_REFRESH)
        .map_err(StoreError::from)?
        .get(key.as_slice())
        .map_err(StoreError::from)?
        .map(|value| value.value().to_vec());
    let refresh = raw.as_deref().map(decode_marker).transpose()?;
    if refresh
        .as_ref()
        .is_some_and(|marker| marker.local_account != local || marker.peer_account != peer)
    {
        return Err(PeerGovernanceRefreshStoreError::Corrupt);
    }
    let staged = refresh
        .as_ref()
        .map(|marker| prepare_staging_guards(read, marker).map(|(_, guards)| guards))
        .transpose()?
        .unwrap_or_default();
    let mut prepared = PreparedContactRefreshCleanup {
        marker: RefreshRawGuard {
            key,
            expected: raw,
            proposed: None,
        },
        staged,
        refresh,
        digest: [0; 32],
    };
    prepared.digest = contact_refresh_cleanup_digest(&prepared)?;
    Ok(prepared)
}

pub(crate) fn check_contact_refresh_cleanup_in_write(
    write: &WriteTransaction,
    prepared: &PreparedContactRefreshCleanup,
) -> Result<(), PeerGovernanceRefreshStoreError> {
    if contact_refresh_cleanup_digest(prepared)? != prepared.digest {
        return Err(PeerGovernanceRefreshStoreError::Corrupt);
    }
    check_refresh_guard(write, schema::PEER_GOVERNANCE_REFRESH, &prepared.marker)?;
    for guard in &prepared.staged {
        check_refresh_guard(write, schema::PEER_GOVERNANCE_STAGING, guard)?;
    }
    Ok(())
}

/// Called only after the same transaction installed a verified complete peer closure.
pub(crate) fn apply_contact_refresh_cleanup_in_write(
    write: &WriteTransaction,
    prepared: &PreparedContactRefreshCleanup,
) -> Result<(), PeerGovernanceRefreshStoreError> {
    check_contact_refresh_cleanup_in_write(write, prepared)?;
    let Some(marker) = &prepared.refresh else {
        return Ok(());
    };
    let frontier = crate::peer_governance::frontier_in_write(
        write,
        marker.local_account,
        marker.peer_account,
    )?
    .ok_or(PeerGovernanceRefreshStoreError::Corrupt)?;
    if frontier.refresh_required {
        return Err(PeerGovernanceRefreshStoreError::Corrupt);
    }
    let mut account = account_usage(write, marker.local_account)?;
    let mut directory = directory_usage(write)?;
    remove_staging(write, marker, &mut account, &mut directory)?;
    account.refresh_count = account
        .refresh_count
        .checked_sub(1)
        .ok_or(PeerGovernanceRefreshStoreError::Corrupt)?;
    directory.refresh_count = directory
        .refresh_count
        .checked_sub(1)
        .ok_or(PeerGovernanceRefreshStoreError::Corrupt)?;
    apply_refresh_guard(write, schema::PEER_GOVERNANCE_REFRESH, &prepared.marker)?;
    persist_usage(write, &account, &directory)
}

fn contact_refresh_cleanup_digest(
    prepared: &PreparedContactRefreshCleanup,
) -> Result<[u8; 32], PeerGovernanceRefreshStoreError> {
    let mut hasher = blake3::Hasher::new_derive_key("hub.contact-refresh-cleanup.v1");
    for guard in std::iter::once(&prepared.marker).chain(&prepared.staged) {
        if guard.proposed.is_some() {
            return Err(PeerGovernanceRefreshStoreError::Corrupt);
        }
        hasher.update(&guard.key);
        let bytes = guard.expected.as_deref().unwrap_or_default();
        hasher.update(
            &u64::try_from(bytes.len())
                .map_err(|_| PeerGovernanceRefreshStoreError::Corrupt)?
                .to_be_bytes(),
        );
        hasher.update(bytes);
    }
    if prepared
        .refresh
        .as_ref()
        .map(encode_exact)
        .transpose()?
        .as_ref()
        != prepared.marker.expected.as_ref()
    {
        return Err(PeerGovernanceRefreshStoreError::Corrupt);
    }
    Ok(*hasher.finalize().as_bytes())
}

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

/// What [`PeerGovernanceRefreshRepository::abort_leftover`] did at startup.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PeerGovernanceLeftoverCleanup {
    /// Leftover markers aborted, their frontiers no longer fail-closed.
    pub aborted: u32,
    /// Markers left in place: unreadable, or their abort failed.
    pub skipped: u32,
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
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let marker_key = refresh_key(local, peer);
        let marker_bytes = read
            .open_table(schema::PEER_GOVERNANCE_REFRESH)
            .map_err(StoreError::from)?
            .get(marker_key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| value.value().to_vec())
            .ok_or(PeerGovernanceRefreshStoreError::RefreshNotFound)?;
        let marker = decode_marker(&marker_bytes)?;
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

        let (operations, staging) = prepare_staging_guards(&read, &marker)?;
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
        let target_manifest_id = authority.manifest().manifest_id;
        if target_manifest_id != closure.target_manifest_id {
            return Err(PeerGovernanceRefreshStoreError::TargetManifestMismatch);
        }
        let mut catalog = ManifestCatalog::new();
        catalog.validate_and_insert(authority.manifest(), &operations)?;
        let validated_manifest = catalog
            .validated_manifest(target_manifest_id)
            .ok_or(PeerGovernanceRefreshStoreError::InvalidEvidence)?;
        if validated_manifest.manifest().manifest_id != target_manifest_id {
            return Err(PeerGovernanceRefreshStoreError::InvalidEvidence);
        }
        let actual_local_governance_frontier =
            self.store.governance().persisted_frontier_token(local)?;
        if actual_local_governance_frontier != expected_local_governance_frontier {
            return Err(PeerGovernanceRefreshStoreError::LocalAuthorityChanged {
                expected: expected_local_governance_frontier.to_vec(),
                actual: actual_local_governance_frontier,
            });
        }
        let local_frontier = read_refresh_guard(
            &read,
            schema::GOVERNANCE_FRONTIER,
            local.as_bytes().to_vec(),
        )?;
        let governance = self
            .store
            .peer_governance()
            .prepare_refresh(local, peer, &operations)
            .map_err(map_refresh_prepare_error)?;
        // The stored closure may already hold the target (a sibling served an older one) or
        // operations the responder lacks; completion installs the validated union.
        let manifest_id = governance.proposed_manifest().manifest_id;
        let inserted_records = u64::try_from(governance.operations().len())
            .map_err(|_| PeerGovernanceRefreshStoreError::QuotaExceeded)?;
        let inserted_bytes = governance
            .operations()
            .iter()
            .try_fold(0_u64, |total, operation| {
                total.checked_add(u64::try_from(operation.canonical_bytes().len()).ok()?)
            })
            .ok_or(PeerGovernanceRefreshStoreError::QuotaExceeded)?;
        let mut account_usage = read_account_usage_for_refresh(&read, local)?;
        let mut directory_usage = read_directory_usage_for_refresh(&read)?;
        account_usage.record_count = account_usage
            .record_count
            .checked_add(inserted_records)
            .ok_or(PeerGovernanceRefreshStoreError::QuotaExceeded)?;
        account_usage.canonical_envelope_bytes = account_usage
            .canonical_envelope_bytes
            .checked_add(inserted_bytes)
            .ok_or(PeerGovernanceRefreshStoreError::QuotaExceeded)?;
        account_usage.staging_record_count = account_usage
            .staging_record_count
            .checked_sub(marker.staged_record_count)
            .ok_or(PeerGovernanceRefreshStoreError::Corrupt)?;
        account_usage.staging_bytes = account_usage
            .staging_bytes
            .checked_sub(marker.staged_bytes)
            .ok_or(PeerGovernanceRefreshStoreError::Corrupt)?;
        account_usage.refresh_count = account_usage
            .refresh_count
            .checked_sub(1)
            .ok_or(PeerGovernanceRefreshStoreError::Corrupt)?;
        directory_usage.record_count = directory_usage
            .record_count
            .checked_add(inserted_records)
            .ok_or(PeerGovernanceRefreshStoreError::QuotaExceeded)?;
        directory_usage.canonical_envelope_bytes = directory_usage
            .canonical_envelope_bytes
            .checked_add(inserted_bytes)
            .ok_or(PeerGovernanceRefreshStoreError::QuotaExceeded)?;
        directory_usage.staging_record_count = directory_usage
            .staging_record_count
            .checked_sub(marker.staged_record_count)
            .ok_or(PeerGovernanceRefreshStoreError::Corrupt)?;
        directory_usage.staging_bytes = directory_usage
            .staging_bytes
            .checked_sub(marker.staged_bytes)
            .ok_or(PeerGovernanceRefreshStoreError::Corrupt)?;
        directory_usage.refresh_count = directory_usage
            .refresh_count
            .checked_sub(1)
            .ok_or(PeerGovernanceRefreshStoreError::Corrupt)?;
        let account_usage = prepare_usage_guard(
            &read,
            schema::PEER_GOVERNANCE_USAGE,
            local.as_bytes().to_vec(),
            repository_usage::encode_peer_governance_usage(&account_usage)?,
        )?;
        let directory_usage = prepare_usage_guard(
            &read,
            schema::PEER_GOVERNANCE_DIRECTORY_USAGE,
            repository_usage::DIRECTORY_USAGE_KEY.to_vec(),
            repository_usage::encode_peer_governance_directory_usage(&directory_usage)?,
        )?;
        let mut prepared = PreparedRefreshCompletion {
            local,
            peer,
            manifest_id,
            marker: RefreshRawGuard {
                key: marker_key.to_vec(),
                expected: Some(marker_bytes),
                proposed: None,
            },
            staging,
            local_frontier,
            expected_local_frontier: expected_local_governance_frontier.to_vec(),
            account_usage,
            directory_usage,
            governance,
            digest: [0; 32],
        };
        prepared.digest = refresh_completion_digest(&prepared)?;
        drop(read);

        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable(&mut write)?;
        apply_refresh_completion_in_write(&write, &prepared)?;
        write.commit().map_err(StoreError::from)?;
        Ok(manifest_id)
    }

    /// Abandons `request_id`'s refresh after a failure: removes its marker and staging and
    /// reopens the stored peer frontier with the evidence it already holds.
    ///
    /// Idempotent. A missing marker, or one another request owns, stays untouched. Returns
    /// whether this call removed the marker.
    pub fn abort(
        &self,
        local: AccountId,
        peer: AccountId,
        request_id: PeerGovernanceRequestId,
    ) -> Result<bool, PeerGovernanceRefreshStoreError> {
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable(&mut write)?;
        let aborted = match marker_in_write(&write, local, peer)? {
            Some(marker) if marker.request.request_id == request_id => {
                abort_marker_in_write(&write, &marker)?
            }
            _ => false,
        };
        if aborted {
            write.commit().map_err(StoreError::from)?;
        } else {
            write.abort().map_err(StoreError::from)?;
        }
        Ok(aborted)
    }

    /// Startup cleanup. No refresh is in flight before the app starts, so every leftover
    /// marker whose stored snapshot still validates is aborted; a marker over invalid evidence
    /// keeps its frontier fail-closed. Each marker is aborted in its own transaction, so a marker
    /// that does not decode or cannot be aborted is skipped, counted and kept for the store
    /// checks, and never stops the cleanup of the others.
    pub fn abort_leftover(&self) -> Result<PeerGovernanceLeftoverCleanup, StoreError> {
        let mut cleanup = PeerGovernanceLeftoverCleanup::default();
        let markers = {
            let read = self.store.database().begin_read()?;
            let table = read.open_table(schema::PEER_GOVERNANCE_REFRESH)?;
            let mut markers = Vec::new();
            for row in table.iter()? {
                let (_, value) = row?;
                match decode_marker(value.value()) {
                    Ok(marker) => markers.push(marker),
                    Err(_) => cleanup.skipped = cleanup.skipped.saturating_add(1),
                }
            }
            markers
        };
        for marker in &markers {
            match self.abort_leftover_marker(marker) {
                Ok(true) => cleanup.aborted = cleanup.aborted.saturating_add(1),
                Ok(false) => {}
                Err(_) => cleanup.skipped = cleanup.skipped.saturating_add(1),
            }
        }
        Ok(cleanup)
    }

    fn abort_leftover_marker(
        &self,
        marker: &PeerGovernanceRefresh,
    ) -> Result<bool, PeerGovernanceRefreshStoreError> {
        let mut write = self
            .store
            .database()
            .begin_write()
            .map_err(StoreError::from)?;
        durable(&mut write)?;
        if abort_marker_in_write(&write, marker)? {
            write.commit().map_err(StoreError::from)?;
            Ok(true)
        } else {
            write.abort().map_err(StoreError::from)?;
            Ok(false)
        }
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

/// Removes one marker, its staging and its usage, and clears the frontier flag `begin` set.
/// The audit ties the flag to the marker, so the flag can only return to `false` here.
fn abort_marker_in_write(
    write: &WriteTransaction,
    marker: &PeerGovernanceRefresh,
) -> Result<bool, PeerGovernanceRefreshStoreError> {
    if !clear_refresh_required_in_write(write, marker.local_account, marker.peer_account)? {
        return Ok(false);
    }
    let mut account = account_usage(write, marker.local_account)?;
    let mut directory = directory_usage(write)?;
    remove_staging(write, marker, &mut account, &mut directory)?;
    account.refresh_count = account
        .refresh_count
        .checked_sub(1)
        .ok_or(PeerGovernanceRefreshStoreError::Corrupt)?;
    directory.refresh_count = directory
        .refresh_count
        .checked_sub(1)
        .ok_or(PeerGovernanceRefreshStoreError::Corrupt)?;
    write
        .open_table(schema::PEER_GOVERNANCE_REFRESH)
        .map_err(StoreError::from)?
        .remove(refresh_key(marker.local_account, marker.peer_account).as_slice())
        .map_err(StoreError::from)?;
    persist_usage(write, &account, &directory)?;
    Ok(true)
}

fn prepare_staging_guards(
    read: &redb::ReadTransaction,
    marker: &PeerGovernanceRefresh,
) -> Result<(Vec<RootGovernanceEnvelope>, Vec<RefreshRawGuard>), PeerGovernanceRefreshStoreError> {
    let table = read
        .open_table(schema::PEER_GOVERNANCE_STAGING)
        .map_err(StoreError::from)?;
    let (start, end) = staging_range(
        marker.local_account,
        marker.peer_account,
        marker.request.request_id,
    );
    let mut operations = Vec::new();
    let mut guards = Vec::new();
    let mut bytes = 0_u64;
    for row in table
        .range(start.as_slice()..=end.as_slice())
        .map_err(StoreError::from)?
    {
        let (key, value) = row.map_err(StoreError::from)?;
        if key.value().len() != STAGING_KEY_BYTES {
            return Err(PeerGovernanceRefreshStoreError::Corrupt);
        }
        let next_bytes = bytes
            .checked_add(
                u64::try_from(value.value().len())
                    .map_err(|_| PeerGovernanceRefreshStoreError::Corrupt)?,
            )
            .filter(|value| *value <= marker.staged_bytes)
            .ok_or(PeerGovernanceRefreshStoreError::Corrupt)?;
        let operation_id = GovernanceOpId::from_bytes(
            key.value()
                .get(96..128)
                .ok_or(PeerGovernanceRefreshStoreError::Corrupt)?
                .try_into()
                .map_err(|_| PeerGovernanceRefreshStoreError::Corrupt)?,
        );
        let operation: RootGovernanceEnvelope = decode_exact(value.value())?;
        if operation.unsigned.governance_op_id != operation_id {
            return Err(PeerGovernanceRefreshStoreError::Corrupt);
        }
        bytes = next_bytes;
        operations.push(operation);
        guards.push(RefreshRawGuard {
            key: key.value().to_vec(),
            expected: Some(value.value().to_vec()),
            proposed: None,
        });
        if guards.len() as u64 > marker.staged_record_count {
            return Err(PeerGovernanceRefreshStoreError::Corrupt);
        }
    }
    if guards.len() as u64 != marker.staged_record_count || bytes != marker.staged_bytes {
        return Err(PeerGovernanceRefreshStoreError::Corrupt);
    }
    Ok((operations, guards))
}

fn read_account_usage_for_refresh(
    read: &redb::ReadTransaction,
    local: AccountId,
) -> Result<repository_usage::PeerGovernanceUsage, PeerGovernanceRefreshStoreError> {
    let usage = read
        .open_table(schema::PEER_GOVERNANCE_USAGE)
        .map_err(StoreError::from)?
        .get(local.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .map(|value| repository_usage::decode_peer_governance_usage(value.value()))
        .transpose()?
        .ok_or(PeerGovernanceRefreshStoreError::Corrupt)?;
    if usage.local_account != local {
        return Err(PeerGovernanceRefreshStoreError::Corrupt);
    }
    Ok(usage)
}

fn read_directory_usage_for_refresh(
    read: &redb::ReadTransaction,
) -> Result<repository_usage::PeerGovernanceDirectoryUsage, PeerGovernanceRefreshStoreError> {
    read.open_table(schema::PEER_GOVERNANCE_DIRECTORY_USAGE)
        .map_err(StoreError::from)?
        .get(repository_usage::DIRECTORY_USAGE_KEY.as_slice())
        .map_err(StoreError::from)?
        .map(|value| repository_usage::decode_peer_governance_directory_usage(value.value()))
        .transpose()?
        .ok_or(PeerGovernanceRefreshStoreError::Corrupt)
}

fn prepare_usage_guard(
    read: &redb::ReadTransaction,
    table: redb::TableDefinition<&'static [u8], &'static [u8]>,
    key: Vec<u8>,
    proposed: Vec<u8>,
) -> Result<RefreshRawGuard, PeerGovernanceRefreshStoreError> {
    let expected = read
        .open_table(table)
        .map_err(StoreError::from)?
        .get(key.as_slice())
        .map_err(StoreError::from)?
        .map(|value| value.value().to_vec())
        .ok_or(PeerGovernanceRefreshStoreError::Corrupt)?;
    Ok(RefreshRawGuard {
        key,
        expected: Some(expected),
        proposed: Some(proposed),
    })
}

fn read_refresh_guard(
    read: &redb::ReadTransaction,
    table: redb::TableDefinition<&'static [u8], &'static [u8]>,
    key: Vec<u8>,
) -> Result<RefreshRawGuard, PeerGovernanceRefreshStoreError> {
    let expected = read
        .open_table(table)
        .map_err(StoreError::from)?
        .get(key.as_slice())
        .map_err(StoreError::from)?
        .map(|value| value.value().to_vec());
    Ok(RefreshRawGuard {
        key,
        expected: expected.clone(),
        proposed: expected,
    })
}

fn apply_refresh_completion_in_write(
    write: &WriteTransaction,
    prepared: &PreparedRefreshCompletion,
) -> Result<(), PeerGovernanceRefreshStoreError> {
    if refresh_completion_digest(prepared)? != prepared.digest
        || prepared.local == prepared.peer
        || prepared.governance.local_account() != prepared.local
        || prepared.governance.peer_account() != prepared.peer
        || prepared.governance.proposed_manifest().manifest_id != prepared.manifest_id
    {
        return Err(PeerGovernanceRefreshStoreError::InvalidEvidence);
    }
    check_refresh_guard(write, schema::PEER_GOVERNANCE_REFRESH, &prepared.marker)?;
    for guard in &prepared.staging {
        check_refresh_guard(write, schema::PEER_GOVERNANCE_STAGING, guard)?;
    }
    check_refresh_guard(write, schema::GOVERNANCE_FRONTIER, &prepared.local_frontier)?;
    check_refresh_guard(
        write,
        schema::PEER_GOVERNANCE_USAGE,
        &prepared.account_usage,
    )?;
    check_refresh_guard(
        write,
        schema::PEER_GOVERNANCE_DIRECTORY_USAGE,
        &prepared.directory_usage,
    )?;
    let actual_local_frontier = persisted_frontier_in_write(write, prepared.local)?;
    if actual_local_frontier != prepared.expected_local_frontier {
        return Err(PeerGovernanceRefreshStoreError::LocalAuthorityChanged {
            expected: prepared.expected_local_frontier.clone(),
            actual: actual_local_frontier,
        });
    }

    crate::peer_governance::prepared_delta::apply_prepared_in_write(write, &prepared.governance)
        .map_err(map_refresh_apply_error)?;
    for guard in &prepared.staging {
        apply_refresh_guard(write, schema::PEER_GOVERNANCE_STAGING, guard)?;
    }
    apply_refresh_guard(write, schema::PEER_GOVERNANCE_REFRESH, &prepared.marker)?;
    apply_refresh_guard(
        write,
        schema::PEER_GOVERNANCE_USAGE,
        &prepared.account_usage,
    )?;
    apply_refresh_guard(
        write,
        schema::PEER_GOVERNANCE_DIRECTORY_USAGE,
        &prepared.directory_usage,
    )?;
    Ok(())
}

fn check_refresh_guard(
    write: &WriteTransaction,
    table: redb::TableDefinition<&'static [u8], &'static [u8]>,
    guard: &RefreshRawGuard,
) -> Result<(), PeerGovernanceRefreshStoreError> {
    let table = write.open_table(table).map_err(StoreError::from)?;
    let current = table.get(guard.key.as_slice()).map_err(StoreError::from)?;
    if current.as_ref().map(|value| value.value()) != guard.expected.as_deref() {
        return Err(PeerGovernanceRefreshStoreError::ConflictingEvidence);
    }
    Ok(())
}

fn apply_refresh_guard(
    write: &WriteTransaction,
    table: redb::TableDefinition<&'static [u8], &'static [u8]>,
    guard: &RefreshRawGuard,
) -> Result<(), PeerGovernanceRefreshStoreError> {
    let mut table = write.open_table(table).map_err(StoreError::from)?;
    match guard.proposed.as_deref() {
        Some(value) => {
            table
                .insert(guard.key.as_slice(), value)
                .map_err(StoreError::from)?;
        }
        None => {
            table
                .remove(guard.key.as_slice())
                .map_err(StoreError::from)?;
        }
    }
    Ok(())
}

fn refresh_completion_digest(
    prepared: &PreparedRefreshCompletion,
) -> Result<[u8; 32], PeerGovernanceRefreshStoreError> {
    let mut hasher = blake3::Hasher::new_derive_key("hub.prepared-peer-governance-refresh.v1");
    hasher.update(prepared.local.as_bytes());
    hasher.update(prepared.peer.as_bytes());
    hasher.update(prepared.manifest_id.as_bytes());
    refresh_digest_part(&mut hasher, prepared.governance.digest())?;
    for head in &prepared.expected_local_frontier {
        refresh_digest_part(&mut hasher, head.as_bytes())?;
    }
    for guard in std::iter::once(&prepared.marker)
        .chain(&prepared.staging)
        .chain(std::iter::once(&prepared.local_frontier))
        .chain(std::iter::once(&prepared.account_usage))
        .chain(std::iter::once(&prepared.directory_usage))
    {
        refresh_digest_part(&mut hasher, &guard.key)?;
        refresh_digest_optional(&mut hasher, guard.expected.as_deref())?;
        refresh_digest_optional(&mut hasher, guard.proposed.as_deref())?;
    }
    Ok(*hasher.finalize().as_bytes())
}

fn refresh_digest_optional(
    hasher: &mut blake3::Hasher,
    value: Option<&[u8]>,
) -> Result<(), PeerGovernanceRefreshStoreError> {
    match value {
        Some(value) => {
            hasher.update(&[1]);
            refresh_digest_part(hasher, value)
        }
        None => {
            hasher.update(&[0]);
            Ok(())
        }
    }
}

fn refresh_digest_part(
    hasher: &mut blake3::Hasher,
    value: &[u8],
) -> Result<(), PeerGovernanceRefreshStoreError> {
    hasher.update(
        &u64::try_from(value.len())
            .map_err(|_| PeerGovernanceRefreshStoreError::Canonical)?
            .to_be_bytes(),
    );
    hasher.update(value);
    Ok(())
}

fn map_refresh_prepare_error(
    error: PeerGovernanceDeltaPrepareError,
) -> PeerGovernanceRefreshStoreError {
    match error {
        PeerGovernanceDeltaPrepareError::Store(error) => {
            PeerGovernanceRefreshStoreError::Store(error)
        }
        PeerGovernanceDeltaPrepareError::QuotaExceeded => {
            PeerGovernanceRefreshStoreError::QuotaExceeded
        }
        PeerGovernanceDeltaPrepareError::Corrupt => PeerGovernanceRefreshStoreError::Corrupt,
        PeerGovernanceDeltaPrepareError::InvalidScope
        | PeerGovernanceDeltaPrepareError::InvalidEvidence
        | PeerGovernanceDeltaPrepareError::CurrentRefreshRequired
        | PeerGovernanceDeltaPrepareError::CurrentConflict
        | PeerGovernanceDeltaPrepareError::RevisionExhausted => {
            PeerGovernanceRefreshStoreError::InvalidEvidence
        }
    }
}

fn map_refresh_apply_error(
    error: PeerGovernanceDeltaApplyError,
) -> PeerGovernanceRefreshStoreError {
    match error {
        PeerGovernanceDeltaApplyError::Store(error) => {
            PeerGovernanceRefreshStoreError::Store(error)
        }
        PeerGovernanceDeltaApplyError::Manifest(error) => {
            PeerGovernanceRefreshStoreError::ManifestStore(error)
        }
        PeerGovernanceDeltaApplyError::QuotaExceeded => {
            PeerGovernanceRefreshStoreError::QuotaExceeded
        }
        PeerGovernanceDeltaApplyError::Corrupt => PeerGovernanceRefreshStoreError::Corrupt,
        PeerGovernanceDeltaApplyError::InvalidPrepared
        | PeerGovernanceDeltaApplyError::CasChanged
        | PeerGovernanceDeltaApplyError::EvidenceChanged => {
            PeerGovernanceRefreshStoreError::ConflictingEvidence
        }
        #[cfg(test)]
        PeerGovernanceDeltaApplyError::InjectedWriteFault => {
            PeerGovernanceRefreshStoreError::ConflictingEvidence
        }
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
