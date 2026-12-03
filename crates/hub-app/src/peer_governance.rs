use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use hub_core::{
    bounded::BoundedVec,
    governance::GovernanceEnvelope,
    ids::{
        AccountId, DeviceId, GovernanceOpId, IrohEndpointId, ManifestId, PeerGovernanceRequestId,
    },
    manifest::{DeviceManifest, ManifestProofBytes},
    manifest_authority::{
        ManifestAuthorityCarrier, ManifestAuthorityPage, ManifestAuthoritySubject,
    },
    peer_governance::{
        PeerGovernanceEvidenceEntry, PeerGovernanceEvidenceSetHashBody,
        derive_peer_governance_envelope_digest, derive_peer_governance_evidence_set_hash,
    },
    peer_governance_exchange::{
        PeerGovernanceBody, PeerGovernanceClosureIdBody, PeerGovernancePage,
        PeerGovernancePageUnsigned, PeerGovernanceRequest, PeerGovernanceRequestUnsigned,
        PeerGovernanceTargets, derive_peer_governance_closure_id,
    },
    wire::{GovernanceActionKind, PeerGovernanceRequestNonce, WireVersion},
};
use hub_crypto::{
    DeviceKeyBundle, EntropySource, verify_manifest_authority_binding_signature,
    verify_peer_governance_page_signature, verify_peer_governance_request_signature,
};
use hub_net::{
    AuthenticatedTransportPeer, IrohEndpoint, IrohEndpointAddr, PeerGovernanceClient,
    PeerGovernanceService, PeerGovernanceServiceError,
};
use hub_store::PeerGovernanceSnapshot;
use hub_viewbase::validate_complete_governance;
use iroh::Watcher;

use crate::{HubApp, friend_ingress::validate_manifest_proof};

pub struct PeerGovernanceIngress {
    app: Arc<HubApp>,
    local_device: Arc<DeviceKeyBundle>,
    local_manifest: DeviceManifest,
}

impl PeerGovernanceIngress {
    pub fn new(
        app: Arc<HubApp>,
        local_device: Arc<DeviceKeyBundle>,
        local_manifest_proof: ManifestProofBytes,
    ) -> Result<Self, PeerGovernanceError> {
        let local = validate_manifest_proof(&local_manifest_proof)?;
        require_device(&local.manifest, &local_device)?;
        Ok(Self {
            app,
            local_device,
            local_manifest: local.manifest,
        })
    }

    pub fn new_with_manifest(
        app: Arc<HubApp>,
        local_device: Arc<DeviceKeyBundle>,
        local_manifest: DeviceManifest,
    ) -> Result<Self, PeerGovernanceError> {
        require_device(&local_manifest, &local_device)?;
        Ok(Self {
            app,
            local_device,
            local_manifest,
        })
    }

    fn pages(
        &self,
        peer: AuthenticatedTransportPeer,
        request: &PeerGovernanceRequest,
        manifest_authority: &ManifestAuthorityCarrier,
        authority_pages: &[ManifestAuthorityPage],
    ) -> Result<Vec<PeerGovernancePage>, PeerGovernanceError> {
        let unsigned = &request.unsigned;
        let before = self
            .app
            .store()
            .governance()
            .persisted_frontier_token(unsigned.local_account)?;
        let current_manifest = current_manifest(&self.app, unsigned.local_account)?;
        if unsigned.local_account != self.local_manifest.id_body.account_id
            || unsigned.requester_manifest_id != current_manifest.manifest_id
            || unsigned.initiator_endpoint_id != peer.endpoint_id()
        {
            return Err(PeerGovernanceError::Unauthorized);
        }
        require_device(&current_manifest, &self.local_device)?;
        validate_request_authority(
            request,
            manifest_authority,
            authority_pages,
            &current_manifest,
        )?;
        let requester = active_device(
            &current_manifest,
            unsigned.requester_device_id,
            unsigned.requester_device_generation,
        )?;
        let responder = active_device(
            &current_manifest,
            self.local_device.device_id(),
            self.local_device.generation(),
        )?;
        if requester.iroh_endpoint_id != unsigned.initiator_endpoint_id
            || responder.iroh_endpoint_id != unsigned.responder_endpoint_id
        {
            return Err(PeerGovernanceError::Unauthorized);
        }
        verify_peer_governance_request_signature(requester.signing_public_key, request)?;
        let snapshot = self
            .app
            .store()
            .peer_governance()
            .snapshot(unsigned.local_account, unsigned.peer_account)?
            .ok_or(PeerGovernanceError::Unavailable)?;
        if snapshot.frontier.refresh_required {
            return Err(PeerGovernanceError::Unavailable);
        }
        let closure = select_closure(request, &snapshot)?;
        let closure_body = closure_body(request, &closure)?;
        let closure_id = derive_peer_governance_closure_id(&closure_body)?;
        let pages = paginate(
            request,
            &current_manifest,
            &self.local_device,
            closure_id,
            &closure,
        )?;
        ensure_governance_frontier(&self.app, unsigned.local_account, &before)?;
        Ok(pages)
    }
}

impl std::fmt::Debug for PeerGovernanceIngress {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PeerGovernanceIngress")
            .field("account_id", &self.local_manifest.id_body.account_id)
            .field("device_id", &self.local_device.device_id())
            .finish_non_exhaustive()
    }
}

impl PeerGovernanceService for PeerGovernanceIngress {
    async fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        request: PeerGovernanceRequest,
        manifest_authority: ManifestAuthorityCarrier,
        authority_pages: Vec<ManifestAuthorityPage>,
    ) -> Result<Vec<PeerGovernancePage>, PeerGovernanceServiceError> {
        // LOW-5 (TH-32): the request's work runs within the protocol's work permits.
        let _work = self
            .app
            .responder_work
            .admit(crate::responder_work::ResponderProtocol::PeerGovernance)
            .await
            .ok_or(PeerGovernanceServiceError::Rejected)?;
        // Store reads and signatures leave the async worker's other tasks to the pool.
        crate::run_store_work(|| self.pages(peer, &request, &manifest_authority, &authority_pages))
            .map_err(|_| PeerGovernanceServiceError::Rejected)
    }
}

fn validate_request_authority(
    request: &PeerGovernanceRequest,
    carrier: &ManifestAuthorityCarrier,
    pages: &[ManifestAuthorityPage],
    current_manifest: &DeviceManifest,
) -> Result<(), PeerGovernanceError> {
    let binding = &carrier.binding.unsigned;
    if binding.subject != ManifestAuthoritySubject::PeerGovernance(request.request_id)
        || binding.signer_device_id != request.unsigned.requester_device_id
        || binding.signer_device_generation != request.unsigned.requester_device_generation
        || binding.commitment.account_id != request.unsigned.local_account
        || binding.commitment.target_manifest_id != request.unsigned.requester_manifest_id
    {
        return Err(PeerGovernanceError::Unauthorized);
    }
    if binding.commitment.target_manifest_generation != current_manifest.id_body.generation
        || binding.commitment.target_governance_heads != current_manifest.id_body.governance_heads
    {
        return Err(PeerGovernanceError::Unauthorized);
    }
    let signer = active_device(
        current_manifest,
        binding.signer_device_id,
        binding.signer_device_generation,
    )?;
    verify_manifest_authority_binding_signature(signer.signing_public_key, &carrier.binding)?;
    if carrier.requires_pages() == pages.is_empty() {
        return Err(PeerGovernanceError::Unauthorized);
    }
    Ok(())
}

pub struct PeerGovernanceUseCases<'app> {
    app: &'app HubApp,
    client: PeerGovernanceClient,
}

impl<'app> PeerGovernanceUseCases<'app> {
    pub(crate) fn new(app: &'app HubApp) -> Self {
        Self {
            app,
            client: PeerGovernanceClient::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn refresh<E: EntropySource>(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        local_device: &DeviceKeyBundle,
        local_manifest_proof: &ManifestProofBytes,
        responder_device_id: DeviceId,
        responder_device_generation: u32,
        peer_account: AccountId,
        target_manifest_id: ManifestId,
        target_governance_op_ids: Vec<GovernanceOpId>,
        entropy: &mut E,
    ) -> Result<PeerGovernanceRefreshResult, PeerGovernanceError> {
        let local = validate_manifest_proof(local_manifest_proof)?;
        let authority = crate::CurrentManifestAuthority::from_manifest_and_operations(
            local.manifest,
            local.proof.governance_operations.into_inner(),
        )?;
        self.refresh_with_authority(
            endpoint,
            destination,
            local_device,
            &authority,
            responder_device_id,
            responder_device_generation,
            peer_account,
            target_manifest_id,
            target_governance_op_ids,
            entropy,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn refresh_with_authority<E: EntropySource>(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        local_device: &DeviceKeyBundle,
        local_authority: &crate::CurrentManifestAuthority,
        responder_device_id: DeviceId,
        responder_device_generation: u32,
        peer_account: AccountId,
        target_manifest_id: ManifestId,
        target_governance_op_ids: Vec<GovernanceOpId>,
        entropy: &mut E,
    ) -> Result<PeerGovernanceRefreshResult, PeerGovernanceError> {
        let account_id = local_authority.manifest().id_body.account_id;
        let before = self
            .app
            .store()
            .governance()
            .persisted_frontier_token(account_id)?;
        let current_manifest = current_manifest(self.app, account_id)?;
        if current_manifest.manifest_id != local_authority.manifest().manifest_id
            || current_manifest.id_body.account_id == peer_account
        {
            return Err(PeerGovernanceError::Unauthorized);
        }
        require_device(&current_manifest, local_device)?;
        let requester = active_device(
            &current_manifest,
            local_device.device_id(),
            local_device.generation(),
        )?;
        let responder = active_device(
            &current_manifest,
            responder_device_id,
            responder_device_generation,
        )?;
        let destination_id = IrohEndpointId::from_bytes(*destination.id.as_bytes());
        if responder.iroh_endpoint_id != destination_id {
            return Err(PeerGovernanceError::Unauthorized);
        }
        let mut nonce = [0_u8; 32];
        entropy.fill(&mut nonce)?;
        let request = local_device.sign_peer_governance_request(PeerGovernanceRequestUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            local_account: current_manifest.id_body.account_id,
            peer_account,
            target_manifest_id,
            target_governance_op_ids: PeerGovernanceTargets::new(target_governance_op_ids)?,
            requester_device_id: local_device.device_id(),
            requester_device_generation: local_device.generation(),
            requester_manifest_id: current_manifest.manifest_id,
            initiator_endpoint_id: requester.iroh_endpoint_id,
            responder_endpoint_id: destination_id,
            request_nonce: PeerGovernanceRequestNonce::from_bytes(nonce),
            limit: 512,
        })?;
        self.app
            .store()
            .peer_governance_refresh()
            .begin(request.clone())?;
        let mut begun = BegunRefresh {
            store: self.app.shared_store(),
            local_account: request.unsigned.local_account,
            peer_account,
            request_id: request.request_id,
            completed: false,
        };
        // F9: the attempt counts when it finishes, whether it succeeds, fails, times out or
        // finds the peer unreachable, but only with local connectivity or a peer answer. An
        // attempt that never begins (begin above fails, or no network runs the call) never
        // reaches this guard.
        let connected = endpoint
            .home_relay_status()
            .get()
            .iter()
            .any(|status| status.is_connected());
        let mut attempt = RefreshAttempt::new(
            self.app,
            request.unsigned.local_account,
            peer_account,
            connected,
        );
        let outcome: Result<PeerGovernanceRefreshResult, PeerGovernanceError> = async {
            let authority =
                local_authority.for_peer_governance_request(local_device, request.request_id)?;
            let pages = self
                .client
                .fetch(
                    endpoint,
                    destination,
                    &request,
                    &authority.carrier,
                    &authority.pages,
                )
                .await?;
            // Any answer from the peer proves the attempt had connectivity.
            attempt.peer_answered = true;
            let mut operations = Vec::new();
            for page in &pages {
                if page.unsigned.responder_device_id != responder_device_id
                    || page.unsigned.responder_device_generation != responder_device_generation
                    || page.unsigned.responder_manifest_id != current_manifest.manifest_id
                {
                    return Err(PeerGovernanceError::InvalidClosure);
                }
                verify_peer_governance_page_signature(responder.signing_public_key, page)?;
                operations.extend(page.unsigned.envelopes.as_slice().iter().cloned());
            }
            let closure = closure_body(&request, &operations)?;
            let closure_id = derive_peer_governance_closure_id(&closure)?;
            if pages
                .iter()
                .any(|page| page.unsigned.closure_id != closure_id)
            {
                return Err(PeerGovernanceError::InvalidClosure);
            }
            ensure_governance_frontier(self.app, account_id, &before)?;
            for page in &pages {
                ensure_governance_frontier(self.app, account_id, &before)?;
                self.app
                    .store()
                    .peer_governance_refresh()
                    .stage_page(page)?;
            }
            ensure_governance_frontier(self.app, account_id, &before)?;
            let manifest_id = self
                .app
                .store()
                .peer_governance_refresh()
                .complete(
                    request.unsigned.local_account,
                    peer_account,
                    &closure,
                    &before,
                )
                .map_err(map_refresh_completion_error)?;
            begun.completed = true;
            attempt.completed = true;
            let frontier = self
                .app
                .store()
                .peer_governance()
                .snapshot(request.unsigned.local_account, peer_account)?
                .ok_or(PeerGovernanceError::Unavailable)?
                .frontier;
            Ok(PeerGovernanceRefreshResult {
                manifest_id,
                frontier,
            })
        }
        .await;
        attempt.finish().await;
        outcome
    }
}

/// F9: counts one online refresh attempt when it finishes, by success or by any failure. Drop
/// runs on every return path after the refresh marker began, including a timed-out future.
struct RefreshAttempt<'app> {
    app: &'app HubApp,
    local_account: AccountId,
    peer_account: AccountId,
    completed: bool,
    /// The endpoint had a connected home relay when the attempt began.
    connected: bool,
    /// The peer answered the refresh request at all.
    peer_answered: bool,
    /// The normal return path already recorded the attempt.
    finished: bool,
}

impl<'app> RefreshAttempt<'app> {
    const fn new(
        app: &'app HubApp,
        local_account: AccountId,
        peer_account: AccountId,
        connected: bool,
    ) -> Self {
        Self {
            app,
            local_account,
            peer_account,
            completed: false,
            connected,
            peer_answered: false,
            finished: false,
        }
    }

    /// F9: an attempt with no local connectivity and no peer answer did not really run.
    const fn counted(&self) -> bool {
        self.connected || self.peer_answered
    }

    /// F9: records the attempt off the async workers on the normal return path.
    async fn finish(mut self) {
        self.app
            .note_peer_governance_refresh_attempt_finished(
                self.local_account,
                self.peer_account,
                self.completed,
                self.counted(),
            )
            .await;
        self.finished = true;
    }
}

impl Drop for RefreshAttempt<'_> {
    fn drop(&mut self) {
        // Cancellation is the only path that reaches here, because `finish` consumes the guard
        // and runs the blocking-pool write first.
        if !self.finished {
            self.app.note_peer_governance_refresh_attempt_finished_now(
                self.local_account,
                self.peer_account,
                self.completed,
                self.counted(),
            );
        }
    }
}

/// Aborts the marker `begin` created unless the refresh completed, so a failed or dropped
/// refresh (an attempt timeout drops the future) never leaves the peer fail-closed.
struct BegunRefresh {
    store: Arc<hub_store::Store>,
    local_account: AccountId,
    peer_account: AccountId,
    request_id: PeerGovernanceRequestId,
    completed: bool,
}

impl Drop for BegunRefresh {
    fn drop(&mut self) {
        if self.completed {
            return;
        }
        if let Err(error) = self.store.peer_governance_refresh().abort(
            self.local_account,
            self.peer_account,
            self.request_id,
        ) {
            tracing::warn!(
                peer = ?self.peer_account,
                ?error,
                "peer authority refresh: abandoned refresh cleanup failed; it is retried"
            );
            retry_abort(
                Arc::clone(&self.store),
                self.local_account,
                self.peer_account,
                self.request_id,
            );
        }
    }
}

/// The first wait before a failed marker abort is tried again, and the most it grows to.
const ABORT_RETRY_FIRST: std::time::Duration = std::time::Duration::from_secs(1);
const ABORT_RETRY_CAP: std::time::Duration = std::time::Duration::from_secs(60);
/// How long one retry task keeps trying; past it the startup cleanup (`abort_leftover`) takes
/// the marker at the next start.
const ABORT_RETRY_LIFETIME: std::time::Duration = std::time::Duration::from_secs(60 * 60);

/// The one abort retry per (store, local, peer) and the request it retries: a newer failed
/// abort for the pair takes the task over instead of starting a second one.
type AbortKey = (usize, AccountId, AccountId);
static ABORT_RETRIES: std::sync::Mutex<BTreeMap<AbortKey, PeerGovernanceRequestId>> =
    std::sync::Mutex::new(BTreeMap::new());

/// Records `request_id` as the abort to retry for `key`; answers whether a task must start.
fn claim_abort_retry(key: AbortKey, request_id: PeerGovernanceRequestId) -> bool {
    ABORT_RETRIES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(key, request_id)
        .is_none()
}

/// The request the task for `key` retries now; `None` ends the task (and clears the key).
fn current_abort_retry(key: AbortKey, done: bool) -> Option<PeerGovernanceRequestId> {
    let mut retries = ABORT_RETRIES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if done {
        retries.remove(&key);
        return None;
    }
    retries.get(&key).copied()
}

/// Never-brick A10: a marker whose abort failed (a write error) would keep the peer fail-closed
/// until a restart. The abort is retried with a capped backoff until it is done, a newer
/// refresh replaced the marker (the abort then answers `Ok(false)`), or the task's lifetime
/// ends. One task per (store, local, peer): a failing store never piles tasks up.
fn retry_abort(
    store: Arc<hub_store::Store>,
    local_account: AccountId,
    peer_account: AccountId,
    request_id: PeerGovernanceRequestId,
) {
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        // No runtime: the startup cleanup (`abort_leftover`) clears it at the next start.
        return;
    };
    let key = (Arc::as_ptr(&store) as usize, local_account, peer_account);
    if !claim_abort_retry(key, request_id) {
        return;
    }
    runtime.spawn(async move {
        let started = tokio::time::Instant::now();
        let mut wait = ABORT_RETRY_FIRST;
        loop {
            tokio::time::sleep(wait).await;
            let Some(request_id) = current_abort_retry(key, false) else {
                return;
            };
            let store = Arc::clone(&store);
            let aborted = tokio::task::spawn_blocking(move || {
                store
                    .peer_governance_refresh()
                    .abort(local_account, peer_account, request_id)
            })
            .await;
            let done =
                matches!(aborted, Ok(Ok(_)) | Err(_)) || started.elapsed() >= ABORT_RETRY_LIFETIME;
            if done {
                current_abort_retry(key, true);
                return;
            }
            wait = (wait * 2).min(ABORT_RETRY_CAP);
        }
    });
}

#[cfg(test)]
mod abort_retry_tests {
    use super::*;

    /// Never-brick A10: a second failed abort for the same pair takes the running task over;
    /// it never starts another.
    #[test]
    fn one_abort_retry_task_per_pair() {
        let key = (
            7_usize,
            AccountId::from_bytes([1; 32]),
            AccountId::from_bytes([2; 32]),
        );
        let first = PeerGovernanceRequestId::from_bytes([3; 32]);
        let second = PeerGovernanceRequestId::from_bytes([4; 32]);
        assert!(claim_abort_retry(key, first));
        assert!(!claim_abort_retry(key, second), "no second task");
        assert_eq!(current_abort_retry(key, false), Some(second));
        assert_eq!(current_abort_retry(key, true), None);
        assert!(
            claim_abort_retry(key, first),
            "a finished task frees the pair"
        );
        current_abort_retry(key, true);
    }
}

fn select_closure(
    request: &PeerGovernanceRequest,
    snapshot: &PeerGovernanceSnapshot,
) -> Result<Vec<GovernanceEnvelope>, PeerGovernanceError> {
    let by_id = snapshot
        .operations
        .iter()
        .map(|operation| (operation.unsigned.governance_op_id, operation))
        .collect::<BTreeMap<_, _>>();
    let mut selected = request
        .unsigned
        .target_governance_op_ids
        .as_slice()
        .iter()
        .copied()
        .collect::<BTreeSet<_>>();
    selected.extend(snapshot.operations.iter().filter_map(|operation| {
        (operation.unsigned.id_body.action_kind == GovernanceActionKind::REVOKE_WITH_LANES)
            .then_some(operation.unsigned.governance_op_id)
    }));
    let mut pending = selected.iter().copied().collect::<Vec<_>>();
    while let Some(operation_id) = pending.pop() {
        let operation = by_id
            .get(&operation_id)
            .ok_or(PeerGovernanceError::Unavailable)?;
        for parent in operation.closure_parents(|parent| by_id.contains_key(parent)) {
            if selected.insert(*parent) {
                pending.push(*parent);
            }
        }
    }
    let closure = selected
        .into_iter()
        .map(|operation_id| by_id[&operation_id].clone())
        .collect::<Vec<_>>();
    let manifest = validate_complete_governance(request.unsigned.peer_account, &closure)?
        .authority_snapshot()?
        .manifest()
        .manifest_id;
    if manifest != request.unsigned.target_manifest_id {
        return Err(PeerGovernanceError::Unavailable);
    }
    Ok(closure)
}

fn closure_body(
    request: &PeerGovernanceRequest,
    operations: &[GovernanceEnvelope],
) -> Result<PeerGovernanceClosureIdBody, PeerGovernanceError> {
    let entries = operations
        .iter()
        .map(|operation| {
            Ok(PeerGovernanceEvidenceEntry {
                governance_op_id: operation.unsigned.governance_op_id,
                envelope_digest: derive_peer_governance_envelope_digest(operation)?,
            })
        })
        .collect::<Result<Vec<_>, PeerGovernanceError>>()?;
    let hash_body = PeerGovernanceEvidenceSetHashBody::new(
        request.unsigned.local_account,
        request.unsigned.peer_account,
        entries,
    )?;
    Ok(PeerGovernanceClosureIdBody {
        version: WireVersion::new(),
        local_account: request.unsigned.local_account,
        peer_account: request.unsigned.peer_account,
        target_manifest_id: request.unsigned.target_manifest_id,
        target_governance_op_ids: request.unsigned.target_governance_op_ids.clone(),
        evidence_set_hash: derive_peer_governance_evidence_set_hash(&hash_body)?,
        record_count: u64::try_from(operations.len())
            .map_err(|_| PeerGovernanceError::InvalidClosure)?,
    })
}

fn paginate(
    request: &PeerGovernanceRequest,
    manifest: &DeviceManifest,
    local_device: &DeviceKeyBundle,
    closure_id: hub_core::ids::PeerGovernanceClosureId,
    operations: &[GovernanceEnvelope],
) -> Result<Vec<PeerGovernancePage>, PeerGovernanceError> {
    let limit = usize::from(request.unsigned.limit);
    let mut pages = Vec::new();
    let mut start = 0;
    while start < operations.len() {
        let maximum = (start + limit).min(operations.len());
        // A page that fits stays fitting with fewer envelopes: try the largest first, then
        // binary-search the largest end that fits, signing O(log limit) pages, not O(limit).
        let sign = |end: usize| -> Result<Option<PeerGovernancePage>, PeerGovernanceError> {
            let complete = end == operations.len();
            let envelopes = operations[start..end].to_vec();
            let page = local_device.sign_peer_governance_page(PeerGovernancePageUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                request_id: request.request_id,
                request_nonce: request.unsigned.request_nonce,
                local_account: request.unsigned.local_account,
                peer_account: request.unsigned.peer_account,
                target_manifest_id: request.unsigned.target_manifest_id,
                responder_device_id: local_device.device_id(),
                responder_device_generation: local_device.generation(),
                responder_manifest_id: manifest.manifest_id,
                initiator_endpoint_id: request.unsigned.initiator_endpoint_id,
                responder_endpoint_id: request.unsigned.responder_endpoint_id,
                closure_id,
                page_index: u32::try_from(pages.len())
                    .map_err(|_| PeerGovernanceError::InvalidPagination)?,
                next_cursor: (!complete).then(|| {
                    envelopes
                        .last()
                        .expect("page is nonempty")
                        .unsigned
                        .governance_op_id
                }),
                envelopes: BoundedVec::new(envelopes)?,
                complete,
            })?;
            Ok(PeerGovernanceBody::from_page(&page).is_ok().then_some(page))
        };
        let (end, page) = match sign(maximum)? {
            Some(page) => (maximum, page),
            None => {
                let (mut fits, mut too_big) = (None, maximum);
                let mut low = start + 1;
                while low < too_big {
                    let middle = low + (too_big - low) / 2;
                    match sign(middle)? {
                        Some(page) => {
                            fits = Some((middle, page));
                            low = middle + 1;
                        }
                        None => too_big = middle,
                    }
                }
                fits.ok_or(PeerGovernanceError::Unavailable)?
            }
        };
        pages.push(page);
        start = end;
    }
    Ok(pages)
}

fn current_manifest(
    app: &HubApp,
    account_id: AccountId,
) -> Result<DeviceManifest, PeerGovernanceError> {
    // The authority cached at the durable frontier; governance is reloaded only without it.
    if let Ok(Some(authority)) = app.cached_current_authority(account_id) {
        return Ok(authority.manifest().clone());
    }
    let repository = app.store().governance();
    let first = repository.load_page(account_id, None, 512)?;
    let frontier = first.frontier.clone();
    let mut operations = first.operations;
    let mut cursor = first.next_operation_id;
    while let Some(after) = cursor {
        let page = repository.load_continuation_page(account_id, after, &frontier, 512)?;
        operations.extend(page.operations);
        cursor = page.next_operation_id;
    }
    let complete = validate_complete_governance(account_id, &operations)?;
    if complete.reduction().governance_heads != frontier {
        return Err(PeerGovernanceError::Unavailable);
    }
    Ok(complete.authority_snapshot()?.manifest().clone())
}

fn ensure_governance_frontier(
    app: &HubApp,
    account_id: AccountId,
    expected: &[GovernanceOpId],
) -> Result<(), PeerGovernanceError> {
    if app
        .store()
        .governance()
        .persisted_frontier_token(account_id)?
        != expected
    {
        return Err(PeerGovernanceError::AuthorityChanged);
    }
    Ok(())
}

fn map_refresh_completion_error(
    error: hub_store::PeerGovernanceRefreshStoreError,
) -> PeerGovernanceError {
    match error {
        hub_store::PeerGovernanceRefreshStoreError::LocalAuthorityChanged { .. } => {
            PeerGovernanceError::AuthorityChanged
        }
        error => PeerGovernanceError::RefreshStore(error),
    }
}

fn require_device(
    manifest: &DeviceManifest,
    device: &DeviceKeyBundle,
) -> Result<(), PeerGovernanceError> {
    crate::friend_ingress::check_local_device(manifest, device)
        .map_err(|_| PeerGovernanceError::Unauthorized)
}

fn active_device(
    manifest: &DeviceManifest,
    device_id: DeviceId,
    generation: u32,
) -> Result<&hub_core::manifest::ActiveDeviceEntry, PeerGovernanceError> {
    manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| entry.device_id == device_id && entry.device_generation == generation)
        .ok_or(PeerGovernanceError::Unauthorized)
}

#[cfg(test)]
mod tests {
    use hub_core::{
        bounded::BoundedVec,
        governance::GovernanceRefs,
        ids::{ManifestAuthorityEvidenceSetHash, PeerGovernanceRequestId},
        manifest_authority::{
            ManifestAuthorityBindingUnsigned, ManifestAuthorityCarrier,
            ManifestAuthorityCommitment, ManifestAuthoritySubject,
        },
        peer_governance_exchange::derive_peer_governance_request_id,
        wire::{Ed25519Signature, WireVersion},
    };
    use hub_crypto::{AccountMnemonic, EntropyError, EntropySource};

    use super::*;

    struct PatternEntropy(u8);

    impl EntropySource for PatternEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            destination.fill(self.0);
            self.0 = self.0.wrapping_add(1);
            Ok(())
        }
    }

    fn manifest() -> DeviceManifest {
        let root = AccountMnemonic::import(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        )
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(1)).unwrap();
        let authorization = root
            .authorize_device(
                &device,
                IrohEndpointId::from_bytes([2; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        validate_complete_governance(root.account_id(), std::slice::from_ref(&authorization))
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone()
    }

    #[test]
    fn peer_governance_authority_subject_and_signer_fail_closed_before_proof_use() {
        let manifest = manifest();
        let requester = DeviceKeyBundle::generate(1, &mut PatternEntropy(11)).unwrap();
        let other = DeviceKeyBundle::generate(1, &mut PatternEntropy(21)).unwrap();
        let unsigned = PeerGovernanceRequestUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            local_account: manifest.id_body.account_id,
            peer_account: AccountId::from_bytes([31; 32]),
            target_manifest_id: ManifestId::from_bytes([32; 32]),
            target_governance_op_ids: BoundedVec::new(vec![GovernanceOpId::from_bytes([33; 32])])
                .unwrap(),
            requester_device_id: requester.device_id(),
            requester_device_generation: requester.generation(),
            requester_manifest_id: manifest.manifest_id,
            initiator_endpoint_id: IrohEndpointId::from_bytes([34; 32]),
            responder_endpoint_id: IrohEndpointId::from_bytes([35; 32]),
            request_nonce: PeerGovernanceRequestNonce::from_bytes([36; 32]),
            limit: 1,
        };
        let request = PeerGovernanceRequest {
            version: WireVersion::new(),
            request_id: derive_peer_governance_request_id(&unsigned).unwrap(),
            unsigned,
            requester_signature: Ed25519Signature::from_bytes([37; 64]),
        };
        let commitment = ManifestAuthorityCommitment {
            version: WireVersion::new(),
            account_id: manifest.id_body.account_id,
            target_manifest_id: manifest.manifest_id,
            target_manifest_generation: manifest.id_body.generation,
            target_governance_heads: manifest.id_body.governance_heads.clone(),
            evidence_set_hash: ManifestAuthorityEvidenceSetHash::from_bytes([38; 32]),
            operation_count: 1,
            aggregate_closure_byte_count: 1,
        };
        let wrong_subject = requester
            .sign_manifest_authority_binding(ManifestAuthorityBindingUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                subject: ManifestAuthoritySubject::PeerGovernance(
                    PeerGovernanceRequestId::from_bytes([39; 32]),
                ),
                signer_device_id: requester.device_id(),
                signer_device_generation: requester.generation(),
                commitment: commitment.clone(),
            })
            .unwrap();
        let wrong_signer = other
            .sign_manifest_authority_binding(ManifestAuthorityBindingUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                subject: ManifestAuthoritySubject::PeerGovernance(request.request_id),
                signer_device_id: other.device_id(),
                signer_device_generation: other.generation(),
                commitment,
            })
            .unwrap();
        for binding in [wrong_subject, wrong_signer] {
            let carrier = ManifestAuthorityCarrier {
                version: WireVersion::new(),
                binding,
                inline_manifest_proof: None,
            };
            assert!(matches!(
                validate_request_authority(&request, &carrier, &[], &manifest),
                Err(PeerGovernanceError::Unauthorized)
            ));
        }
    }

    /// A store holding one valid peer closure with a refresh begun over it.
    fn begun_refresh(
        directory: &std::path::Path,
    ) -> (
        hub_store::Store,
        AccountId,
        AccountId,
        PeerGovernanceRequest,
    ) {
        let peer_root = AccountMnemonic::import(
            "legal winner thank year wave sausage worth useful legal winner thank yellow",
        )
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
        let peer_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(41)).unwrap();
        let authorization = peer_root
            .authorize_device(
                &peer_device,
                IrohEndpointId::from_bytes([42; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let local_account = AccountId::from_bytes([44; 32]);
        let peer_account = peer_root.account_id();
        let store = hub_store::Store::open(Some(directory)).unwrap();
        store
            .peer_governance()
            .merge_verified_closure(
                local_account,
                peer_account,
                std::slice::from_ref(&authorization),
            )
            .unwrap();
        let requester = DeviceKeyBundle::generate(1, &mut PatternEntropy(51)).unwrap();
        let request = requester
            .sign_peer_governance_request(PeerGovernanceRequestUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                local_account,
                peer_account,
                target_manifest_id: ManifestId::from_bytes([52; 32]),
                target_governance_op_ids: BoundedVec::new(vec![
                    authorization.unsigned.governance_op_id,
                ])
                .unwrap(),
                requester_device_id: requester.device_id(),
                requester_device_generation: requester.generation(),
                requester_manifest_id: ManifestId::from_bytes([53; 32]),
                initiator_endpoint_id: IrohEndpointId::from_bytes([54; 32]),
                responder_endpoint_id: IrohEndpointId::from_bytes([55; 32]),
                request_nonce: PeerGovernanceRequestNonce::from_bytes([56; 32]),
                limit: 16,
            })
            .unwrap();
        store
            .peer_governance_refresh()
            .begin(request.clone())
            .unwrap();
        assert!(
            store
                .peer_governance()
                .snapshot(local_account, peer_account)
                .unwrap()
                .unwrap()
                .frontier
                .refresh_required
        );
        (store, local_account, peer_account, request)
    }

    #[test]
    fn offline_sibling_failed_refresh_aborts_its_marker_and_keeps_delivery_open() {
        let directory = tempfile::tempdir().unwrap();
        let (store, local_account, peer_account, request) = begun_refresh(directory.path());
        let store = Arc::new(store);
        drop(BegunRefresh {
            store: Arc::clone(&store),
            local_account,
            peer_account,
            request_id: request.request_id,
            completed: true,
        });
        assert!(
            store
                .peer_governance_refresh()
                .marker(local_account, peer_account)
                .unwrap()
                .is_some(),
            "a completed refresh leaves its marker to the completion"
        );

        drop(BegunRefresh {
            store: Arc::clone(&store),
            local_account,
            peer_account,
            request_id: request.request_id,
            completed: false,
        });

        assert!(
            store
                .peer_governance_refresh()
                .marker(local_account, peer_account)
                .unwrap()
                .is_none()
        );
        assert!(
            !store
                .peer_governance()
                .snapshot(local_account, peer_account)
                .unwrap()
                .unwrap()
                .frontier
                .refresh_required,
            "the contact's delivery is not blocked by an abandoned refresh"
        );
    }

    #[test]
    fn offline_sibling_reopened_app_aborts_a_leftover_refresh_marker() {
        let directory = tempfile::tempdir().unwrap();
        let (store, local_account, peer_account, _) = begun_refresh(directory.path());
        drop(store);

        let app = HubApp::open(Some(directory.path())).unwrap();

        assert!(
            app.store()
                .peer_governance_refresh()
                .marker(local_account, peer_account)
                .unwrap()
                .is_none()
        );
        assert!(
            !app.store()
                .peer_governance()
                .snapshot(local_account, peer_account)
                .unwrap()
                .unwrap()
                .frontier
                .refresh_required
        );
        drop(app);
        HubApp::open(Some(directory.path())).expect("the store audit holds after cleanup");
    }

    #[test]
    fn refresh_completion_authority_change_maps_to_app_error() {
        assert!(matches!(
            map_refresh_completion_error(
                hub_store::PeerGovernanceRefreshStoreError::LocalAuthorityChanged {
                    expected: Vec::new(),
                    actual: vec![GovernanceOpId::from_bytes([1; 32])],
                }
            ),
            PeerGovernanceError::AuthorityChanged
        ));
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerGovernanceRefreshResult {
    /// The installed peer manifest: that of the union of the stored and the fetched closure.
    pub manifest_id: ManifestId,
    pub frontier: hub_core::peer_governance::PeerGovernanceFrontier,
}

#[derive(Debug, thiserror::Error)]
pub enum PeerGovernanceError {
    #[error(transparent)]
    ManifestAuthority(#[from] crate::ManifestAuthorityError),
    #[error(transparent)]
    FriendIngress(#[from] crate::FriendIngressError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    Limit(#[from] hub_core::bounded::LimitError),
    #[error(transparent)]
    Shape(#[from] hub_core::peer_governance_exchange::PeerGovernanceExchangeShapeError),
    #[error(transparent)]
    PeerShape(#[from] hub_core::peer_governance::PeerGovernanceError),
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    #[error(transparent)]
    Store(#[from] hub_store::PeerGovernanceStoreError),
    #[error(transparent)]
    GovernanceStore(#[from] hub_store::GovernanceStoreError),
    #[error(transparent)]
    RefreshStore(#[from] hub_store::PeerGovernanceRefreshStoreError),
    #[error(transparent)]
    Network(#[from] hub_net::PeerGovernanceClientError),
    #[error(transparent)]
    Entropy(#[from] hub_crypto::EntropyError),
    #[error(transparent)]
    CompleteGovernance(#[from] hub_viewbase::CompleteGovernanceError),
    #[error(transparent)]
    Manifest(#[from] hub_viewbase::ManifestError),
    #[error("peer-governance peer is not authorized by the current account manifest")]
    Unauthorized,
    #[error("peer-governance closure is unavailable")]
    Unavailable,
    #[error("peer-governance closure is invalid")]
    InvalidClosure,
    #[error("peer-governance pagination is invalid")]
    InvalidPagination,
    #[error("peer-governance authority changed during the operation")]
    AuthorityChanged,
}
