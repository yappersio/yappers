use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use hub_core::{
    bounded::BoundedVec,
    governance::RootGovernanceEnvelope,
    ids::{AccountId, DeviceId, GovernanceOpId, IrohEndpointId, ManifestId},
    manifest::{DeviceManifest, ManifestProofBytes},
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
    DeviceKeyBundle, EntropySource, verify_peer_governance_page_signature,
    verify_peer_governance_request_signature,
};
use hub_net::{
    AuthenticatedTransportPeer, IrohEndpoint, IrohEndpointAddr, PeerGovernanceClient,
    PeerGovernanceService, PeerGovernanceServiceError,
};
use hub_store::PeerGovernanceSnapshot;
use hub_viewbase::validate_complete_governance;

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
    ) -> Result<Vec<PeerGovernancePage>, PeerGovernanceError> {
        let unsigned = &request.unsigned;
        let current_manifest = current_manifest(&self.app, unsigned.local_account)?;
        if current_manifest.manifest_id != self.local_manifest.manifest_id
            || unsigned.requester_manifest_id != current_manifest.manifest_id
            || unsigned.initiator_endpoint_id != peer.endpoint_id()
        {
            return Err(PeerGovernanceError::Unauthorized);
        }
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
        if requester.transport_binding.unsigned.iroh_endpoint_id != unsigned.initiator_endpoint_id
            || responder.transport_binding.unsigned.iroh_endpoint_id
                != unsigned.responder_endpoint_id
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
        paginate(
            request,
            &current_manifest,
            &self.local_device,
            closure_id,
            &closure,
        )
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
    ) -> Result<Vec<PeerGovernancePage>, PeerGovernanceServiceError> {
        self.pages(peer, &request)
            .map_err(|_| PeerGovernanceServiceError::Rejected)
    }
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
        let current_manifest = current_manifest(self.app, local.manifest.id_body.account_id)?;
        if current_manifest.manifest_id != local.manifest.manifest_id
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
        if responder.transport_binding.unsigned.iroh_endpoint_id != destination_id {
            return Err(PeerGovernanceError::Unauthorized);
        }
        let mut nonce = [0_u8; 32];
        entropy.fill(&mut nonce)?;
        let request = local_device.sign_peer_governance_request(PeerGovernanceRequestUnsigned {
            version: WireVersion::new(),
            local_account: current_manifest.id_body.account_id,
            peer_account,
            target_manifest_id,
            target_governance_op_ids: PeerGovernanceTargets::new(target_governance_op_ids)?,
            requester_device_id: local_device.device_id(),
            requester_device_generation: local_device.generation(),
            requester_manifest_id: current_manifest.manifest_id,
            initiator_endpoint_id: requester.transport_binding.unsigned.iroh_endpoint_id,
            responder_endpoint_id: destination_id,
            request_nonce: PeerGovernanceRequestNonce::from_bytes(nonce),
            limit: 512,
        })?;
        self.app
            .store()
            .peer_governance_refresh()
            .begin(request.clone())?;
        let pages = self.client.fetch(endpoint, destination, &request).await?;
        let mut operations = Vec::new();
        for page in &pages {
            if page.unsigned.responder_device_id != responder_device_id
                || page.unsigned.responder_device_generation != responder_device_generation
                || page.unsigned.responder_manifest_id != current_manifest.manifest_id
            {
                return Err(PeerGovernanceError::Unauthorized);
            }
            verify_peer_governance_page_signature(responder.signing_public_key, page)?;
            self.app
                .store()
                .peer_governance_refresh()
                .stage_page(page)?;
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
        let manifest_id = self.app.store().peer_governance_refresh().complete(
            request.unsigned.local_account,
            peer_account,
            &closure,
        )?;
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
}

fn select_closure(
    request: &PeerGovernanceRequest,
    snapshot: &PeerGovernanceSnapshot,
) -> Result<Vec<RootGovernanceEnvelope>, PeerGovernanceError> {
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
        matches!(
            operation.unsigned.id_body.action_kind,
            GovernanceActionKind::REVOKE | GovernanceActionKind::REVOKE_WITH_LANES
        )
        .then_some(operation.unsigned.governance_op_id)
    }));
    let mut pending = selected.iter().copied().collect::<Vec<_>>();
    while let Some(operation_id) = pending.pop() {
        let operation = by_id
            .get(&operation_id)
            .ok_or(PeerGovernanceError::Unavailable)?;
        for parent in operation.unsigned.id_body.parents.as_slice() {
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
    operations: &[RootGovernanceEnvelope],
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
    operations: &[RootGovernanceEnvelope],
) -> Result<Vec<PeerGovernancePage>, PeerGovernanceError> {
    let limit = usize::from(request.unsigned.limit);
    let mut pages = Vec::new();
    let mut start = 0;
    while start < operations.len() {
        let maximum = (start + limit).min(operations.len());
        let mut selected = None;
        for end in (start + 1..=maximum).rev() {
            let complete = end == operations.len();
            let envelopes = operations[start..end].to_vec();
            let page = local_device.sign_peer_governance_page(PeerGovernancePageUnsigned {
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
            if PeerGovernanceBody::from_page(&page).is_ok() {
                selected = Some((end, page));
                break;
            }
        }
        let (end, page) = selected.ok_or(PeerGovernanceError::Unavailable)?;
        pages.push(page);
        start = end;
    }
    Ok(pages)
}

fn current_manifest(
    app: &HubApp,
    account_id: AccountId,
) -> Result<DeviceManifest, PeerGovernanceError> {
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

fn require_device(
    manifest: &DeviceManifest,
    device: &DeviceKeyBundle,
) -> Result<(), PeerGovernanceError> {
    let entry = active_device(manifest, device.device_id(), device.generation())?;
    if entry.signing_public_key != device.signing_key().public_key()
        || entry.encryption_public_key != device.encryption_key().public_key()
    {
        return Err(PeerGovernanceError::Unauthorized);
    }
    Ok(())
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerGovernanceRefreshResult {
    pub manifest_id: ManifestId,
    pub frontier: hub_core::peer_governance::PeerGovernanceFrontier,
}

#[derive(Debug, thiserror::Error)]
pub enum PeerGovernanceError {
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
}
